// SPDX-License-Identifier: CC0-1.0

//! A lifecycle hook's notification target has to RECEIVE the test message, not merely be one
//! the hook's role is permitted to publish to.
//!
//! The RULE under test: `PutLifecycleHook` sends the target the message as part of the call —
//! "when you specify a notification target, Amazon EC2 Auto Scaling sends it a test message.
//! Test messages contain the following additional key-value pair: "Event":
//! "autoscaling:TEST_NOTIFICATION""
//! (`smithy_query(query="doc",shape="PutLifecycleHookType",member="NotificationTargetARN")`),
//! under "the ARN of the IAM role that allows the Auto Scaling group to publish to the
//! specified notification target" (same shape, `RoleARN`) — so the target's OWN service is
//! what decides the call: a target that answers the publish with a failure of its own, because
//! it cannot take the message this service sends it or because it holds no such resource,
//! refuses the request with HTTP 400 `ValidationError` and the publish-failure sentence naming
//! both ARNs, and stores no hook; a target that takes the message is served and HOLDS it.
//!
//! Why it matters: a permission is not a delivery. A hook whose target can never receive a
//! notification is reported as configured here while the same request fails fast on AWS, so
//! the holds that hook takes are never announced to anything and nobody is told the
//! configuration is unusable.
//!
//! The rows span what the rule generalises over: which service holds the target (an Amazon SQS
//! queue, an Amazon SNS topic), whether that service HOLDS the resource the ARN names at all,
//! and — for a queue it does hold — whether the queue takes a message that carries no message
//! group (a standard queue does; a FIFO queue, under either deduplication setting, does not).
//! Every row's role is granted both publish actions on every resource, so no row's outcome can
//! come from a withheld permission: `lifecycle_hook_notification_target_test_message.rs` is
//! where the permission half of the same pair is pinned.
//!
//! IAM, Amazon SQS and Amazon SNS are mounted BESIDE Auto Scaling and Amazon EC2 on the SAME
//! engine, so the publish travels the real in-process callback to a real queue or topic and
//! nothing here reads the publisher's own state for the outcome.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_autoscaling_autoscaling_2011_01_01 as autoscaling;
use service_com_amazonaws_ec2_amazonec2 as ec2_service;
use service_com_amazonaws_iam_awsidentitymanagementv20100508 as iam_service;

use crate::lifecycle_hooks::{create_group, described_hooks, put_hook};
use crate::support::{
    form_encode, iam_query, json_rpc, new_engine, p, seed_launch_templates, tag_value, REGION,
};

/// The launch template every group here is created from — the name the hook harness's own
/// group create names, seeded in the account's Amazon EC2 store.
const TEMPLATE: &str = "lt-1";

/// The transition every hook here is put for ("to create a lifecycle hook for scale-out
/// events, specify autoscaling:EC2_INSTANCE_LAUNCHING",
/// `PutLifecycleHookType$LifecycleTransition`). Spelled out rather than imported from the
/// crate, so a wrong constant in the implementation cannot make a row pass.
const TRANSITION: &str = "autoscaling:EC2_INSTANCE_LAUNCHING";

/// The event a test message carries, from that member's own documentation.
const TEST_NOTIFICATION: &str = "autoscaling:TEST_NOTIFICATION";

/// The API version an Amazon SNS awsQuery client sends.
const SNS_API_VERSION: &str = "2010-03-31";

/// How often a poll re-reads the queue a delivery is observed on.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// How long a poll keeps trying before it gives up — generous, because what it waits for is a
/// CONDITION and not a duration: the delivery is made inside the call it is asserted of.
const POLL_BUDGET: Duration = Duration::from_secs(30);

/// The whole message a request whose target did not receive the test message is refused with:
/// fixed text around the TWO ARNs the request carried. Spelled out here rather than taken from
/// the crate, so the assertion does not take the handler's own word for the sentence.
fn unable_to_publish_message(target_arn: &str, role_arn: &str) -> String {
    format!(
        "Unable to publish test message to notification target {target_arn} using IAM role \
         {role_arn}. Please check your target and role configuration and try to put lifecycle \
         hook again."
    )
}

/// One emulator: Auto Scaling, Amazon EC2, IAM, Amazon SQS and Amazon SNS over ONE shared
/// engine — the five services the decision and the publish travel through.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine = new_engine();
    seed_launch_templates(&engine, &[TEMPLATE]);
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(autoscaling::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(ec2_service::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(iam_service::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_sns_amazonsimplenotificationservice::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    (router, engine)
}

/// One Amazon SQS call over its own wire, which must succeed.
async fn sqs(router: &MultiServiceRouter, case: &str, operation: &str, body: Value) -> Value {
    let (status, parsed) = json_rpc(router, "sqs", "AmazonSQS", "1.0", operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: SQS {operation} expected 200, got {status}: {parsed}"
    );
    parsed
}

/// One awsQuery form call against Amazon SNS, which must succeed.
async fn sns(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    let mut body = format!("Action={action}&Version={SNS_API_VERSION}");
    for (key, value) in params {
        body.push('&');
        body.push_str(key);
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("sns.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20240101/{REGION}/sns/aws4_request, \
                 SignedHeaders=host, Signature=abc"
            ),
        )
        .body(bytes::Bytes::from(body))
        .expect("a valid request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: SNS {action} expected 200, got {status}: {text}"
    );
    text
}

/// One queue of this emulator: its URL and its ARN, both as Amazon SQS reports them.
#[derive(Debug, Clone)]
struct Queue {
    url: String,
    arn: String,
}

/// Create the queue `name` carrying `attributes` through Amazon SQS's own wire.
async fn given_queue(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    attributes: Value,
) -> Queue {
    let created = sqs(
        router,
        case,
        "CreateQueue",
        json!({ "QueueName": name, "Attributes": attributes }),
    )
    .await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueUrl in {created}"))
        .to_string();
    let reported = sqs(
        router,
        case,
        "GetQueueAttributes",
        json!({ "QueueUrl": url, "AttributeNames": ["QueueArn"] }),
    )
    .await;
    let arn = reported["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueArn in {reported}"))
        .to_string();
    Queue { url, arn }
}

/// A queue created and then DELETED: its ARN is a well-formed queue ARN of this account that
/// Amazon SQS holds no queue for, which is what a target the publish cannot land on looks like.
async fn given_absent_queue(router: &MultiServiceRouter, case: &str, name: &str) -> Queue {
    let queue = given_queue(router, case, name, json!({})).await;
    sqs(
        router,
        case,
        "DeleteQueue",
        json!({ "QueueUrl": queue.url.clone() }),
    )
    .await;
    queue
}

/// Create the IAM role `role_name`, trusted by this service's principal and carrying one
/// inline policy that allows BOTH publish actions on every resource, so no row of the table
/// below can be refused for a withheld permission. Answers the ARN IAM itself reports for it.
async fn given_permitted_role(router: &MultiServiceRouter, case: &str, role_name: &str) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "autoscaling.amazonaws.com" },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let (status, body) = iam_query(
        router,
        "CreateRole",
        &[
            p("RoleName", role_name),
            p("AssumeRolePolicyDocument", trust),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: creating the role {role_name:?} expected 200, got {status}: {body}"
    );
    let arn = tag_value(&body, "Arn");
    assert!(
        !arn.is_empty(),
        "case {case:?}: CreateRole must report the role's ARN, got {body}"
    );
    // "Actions defined by Amazon SQS" / "Actions defined by Amazon SNS" (IAM Service
    // Authorization Reference): the actions a delivery to a queue and to a topic perform.
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": ["sqs:SendMessage", "sns:Publish"],
            "Resource": "*",
        }],
    })
    .to_string();
    let (status, body) = iam_query(
        router,
        "PutRolePolicy",
        &[
            p("RoleName", role_name),
            p("PolicyName", "publish"),
            p("PolicyDocument", document),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: storing the inline policy of {role_name:?} expected 200, got {status}: \
         {body}"
    );
    arn
}

/// The `NotificationTargetARN` the group's own reader reports for `hook`, and `None` when it
/// reports no such hook at all.
async fn stored_target(router: &MultiServiceRouter, group: &str, hook: &str) -> Option<String> {
    described_hooks(router, group, &[hook])
        .await
        .first()
        .map(|reported| reported.notification_target_arn.clone())
}

/// Every message waiting on `queue` right now, each read as the document Auto Scaling
/// published.
async fn drain(router: &MultiServiceRouter, case: &str, queue: &Queue) -> Vec<Value> {
    let received = sqs(
        router,
        case,
        "ReceiveMessage",
        json!({ "QueueUrl": queue.url.clone(), "MaxNumberOfMessages": 10 }),
    )
    .await;
    received["Messages"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|message| {
            serde_json::from_str(message["Body"].as_str().unwrap_or_default())
                .unwrap_or(Value::Null)
        })
        .collect()
}

/// Poll `queue` — and ONLY the queue — until it has handed over a message carrying
/// [`TEST_NOTIFICATION`], or the budget runs out. Nothing in this loop calls Auto Scaling.
async fn await_test_notification(
    router: &MultiServiceRouter,
    case: &str,
    queue: &Queue,
) -> Option<Value> {
    let deadline = Instant::now() + POLL_BUDGET;
    loop {
        let found = drain(router, case, queue)
            .await
            .into_iter()
            .find(|document| document["Event"] == json!(TEST_NOTIFICATION));
        if found.is_some() || Instant::now() >= deadline {
            return found;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Which target a row's hook names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    /// The standard queue of this account, which takes a message carrying no message group.
    StandardQueue,
    /// A FIFO queue of this account: "if you do not provide a MessageGroupId when sending a
    /// message to a FIFO queue, the action fails" (Amazon SQS `SendMessage$MessageGroupId`),
    /// and this service's test message carries none.
    FifoQueue,
    /// A second FIFO queue, created with content-based deduplication, so the outcome cannot
    /// rest on the deduplication token either.
    FifoQueueDeduplicatingOnContent,
    /// A queue ARN of this account Amazon SQS holds no queue for.
    AbsentQueue,
    /// A topic of this account.
    Topic,
    /// A topic ARN Amazon SNS holds no topic for.
    AbsentTopic,
}

/// One row of the table: the target the hook names, and whether the put must be refused.
struct Row {
    case: &'static str,
    target: Target,
    refused: bool,
}

/// The rows, spanning which service holds the target, whether it holds the resource at all,
/// and whether a queue it holds takes the message this service sends.
const ROWS: &[Row] = &[
    Row {
        case: "a standard queue, which takes a message carrying no message group",
        target: Target::StandardQueue,
        refused: false,
    },
    Row {
        case: "a FIFO queue, which takes no message carrying no message group",
        target: Target::FifoQueue,
        refused: true,
    },
    Row {
        case: "a FIFO queue deduplicating on content, which takes none either",
        target: Target::FifoQueueDeduplicatingOnContent,
        refused: true,
    },
    Row {
        case: "a queue ARN Amazon SQS holds no queue for",
        target: Target::AbsentQueue,
        refused: true,
    },
    Row {
        case: "a topic of this account",
        target: Target::Topic,
        refused: false,
    },
    Row {
        case: "a topic ARN Amazon SNS holds no topic for",
        target: Target::AbsentTopic,
        refused: true,
    },
];

/// RULE: a put that names a notification target is served exactly when that target's own
/// service TAKES the test message, and refused — with `ValidationError`, the publish-failure
/// sentence naming the target and the role, and NO hook stored — when it answers the publish
/// with a failure, whatever the hook's role is permitted to do.
#[tokio::test]
async fn a_hook_is_refused_when_its_target_cannot_take_the_test_message() {
    let (router, _engine) = emulator();
    let case = "the target table";
    let group = "hook-target-delivery-group";
    create_group(&router, group).await;

    let standard = given_queue(&router, case, "hook-target-standard-q", json!({})).await;
    // "FifoQueue" is what makes a queue a FIFO queue, and its name carries the `.fifo` suffix
    // (Amazon SQS `CreateQueue$Attributes`).
    let fifo = given_queue(
        &router,
        case,
        "hook-target-q.fifo",
        json!({ "FifoQueue": "true" }),
    )
    .await;
    let fifo_content = given_queue(
        &router,
        case,
        "hook-target-content-q.fifo",
        json!({ "FifoQueue": "true", "ContentBasedDeduplication": "true" }),
    )
    .await;
    let absent = given_absent_queue(&router, case, "hook-target-absent-q").await;
    let created = sns(&router, case, "CreateTopic", &[("Name", "hook-target-t")]).await;
    let topic = tag_value(&created, "TopicArn");
    assert!(
        !topic.is_empty(),
        "case {case:?}: CreateTopic must report the topic's ARN, got {created}"
    );
    let absent_topic = format!(
        "arn:aws:sns:{REGION}:{}:hook-target-no-such-topic",
        ::engine::emulator_account_id()
    );

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let target = match row.target {
            Target::StandardQueue => standard.arn.clone(),
            Target::FifoQueue => fifo.arn.clone(),
            Target::FifoQueueDeduplicatingOnContent => fifo_content.arn.clone(),
            Target::AbsentQueue => absent.arn.clone(),
            Target::Topic => topic.clone(),
            Target::AbsentTopic => absent_topic.clone(),
        };
        let role =
            given_permitted_role(&router, case, &format!("hook-target-role-{index}")).await;
        let hook = format!("hook-{index}");
        let (status, code, message) = put_hook(
            &router,
            group,
            &hook,
            &[
                p("LifecycleTransition", TRANSITION),
                p("NotificationTargetARN", target.clone()),
                p("RoleARN", role.clone()),
            ],
        )
        .await;
        let stored = stored_target(&router, group, &hook).await;
        if row.refused {
            assert_eq!(
                (status, code.as_str()),
                (400, "ValidationError"),
                "case {case:?}: expected a 400 ValidationError for {target:?}, got {status} \
                 {code:?}: {message:?}"
            );
            assert_eq!(
                message,
                unable_to_publish_message(&target, &role),
                "case {case:?}: expected the publish-failure sentence, got {message:?}"
            );
            assert_eq!(
                stored, None,
                "case {case:?}: a refused put must store no hook, got {stored:?}"
            );
        } else {
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 for {target:?}, got {status} {code:?}: {message:?}"
            );
            assert_eq!(
                stored,
                Some(target.clone()),
                "case {case:?}: the stored hook must carry the target the put named, got \
                 {stored:?}"
            );
        }
    }

    // The one target that took the message HOLDS it, which is what makes the served rows above
    // a delivery rather than a skipped publish.
    let case = "the standard queue the served row named";
    let delivered = await_test_notification(&router, case, &standard).await;
    assert!(
        delivered.is_some(),
        "case {case:?}: the target of a served put must hold the {TEST_NOTIFICATION} message"
    );
    // And a queue that refused the publish holds nothing: the refusal is the publish failing,
    // not a second message delivered under another name.
    let case = "the FIFO queue a refused row named";
    let left = drain(&router, case, &fifo).await;
    assert!(
        left.is_empty(),
        "case {case:?}: a target that refused the publish must hold nothing, got {left:?}"
    );
}

/// RULE: the pair the publish is attempted with is the one the hook WOULD STAND with, so an
/// update naming only a target it cannot be delivered to is refused under the role the stored
/// hook carries and leaves that hook exactly as it was.
#[tokio::test]
async fn an_update_naming_an_undeliverable_target_leaves_the_stored_hook_alone() {
    let (router, _engine) = emulator();
    let case = "the hook is created against a standard queue";
    let group = "hook-target-update-group";
    create_group(&router, group).await;
    let standard = given_queue(&router, case, "hook-update-standard-q", json!({})).await;
    let fifo = given_queue(
        &router,
        case,
        "hook-update-q.fifo",
        json!({ "FifoQueue": "true" }),
    )
    .await;
    let role = given_permitted_role(&router, case, "hook-update-role").await;
    let hook = "updated";
    let (status, code, message) = put_hook(
        &router,
        group,
        hook,
        &[
            p("LifecycleTransition", TRANSITION),
            p("NotificationTargetARN", standard.arn.clone()),
            p("RoleARN", role.clone()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200, got {status} {code:?}: {message:?}"
    );

    let case = "an update naming a target the message cannot be delivered to";
    let (status, code, message) = put_hook(
        &router,
        group,
        hook,
        &[p("NotificationTargetARN", fifo.arn.clone())],
    )
    .await;
    assert_eq!(
        (status, code.as_str()),
        (400, "ValidationError"),
        "case {case:?}: expected a 400 ValidationError, got {status} {code:?}: {message:?}"
    );
    assert_eq!(
        message,
        unable_to_publish_message(&fifo.arn, &role),
        "case {case:?}: the refusal must name the target the update carried and the role the \
         stored hook carries, got {message:?}"
    );
    let stored = stored_target(&router, group, hook).await;
    assert_eq!(
        stored,
        Some(standard.arn.clone()),
        "case {case:?}: a refused update must leave the stored target alone, got {stored:?}"
    );
}

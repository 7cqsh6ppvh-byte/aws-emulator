// SPDX-License-Identifier: CC0-1.0

//! What a client watching the NOTIFICATION TARGET of a lifecycle hook sees while that hook
//! holds one of its group's instances, and what the pairing of a target with a role requires.
//!
//! The rules under test, each asserted over a SET of inputs rather than one recorded case:
//!
//! 1. A hook standing with a `NotificationTargetARN` receives a message EVERY time one of its
//!    group's instances is put into the wait state that hook holds — the target is there "to
//!    notify you when an instance is in a wait state for the lifecycle hook"
//!    (`smithy_query(query="doc",shape="PutLifecycleHookType",member="NotificationTargetARN")`)
//!    — and that message carries the hold: the `LifecycleActionToken` the wait is completed
//!    with, the group, the hook, the instance, the transition, the hook's own
//!    `NotificationMetadata` and the two ends of the move the instance is mid-way through. The
//!    rows span both transitions a hook can be created for, which service holds the target (an
//!    Amazon SQS queue named directly, an Amazon SNS topic), and whether the hook carries
//!    metadata.
//! 2. The message the target receives and the EventBridge event announcing the same wait state
//!    report ONE hold: every member they share carries the same value, and the token either of
//!    them carries completes the action, so the instance proceeds. The envelope of that event
//!    comes from this service's own `source` and names the Auto Scaling GROUP alone in
//!    `resources` — the instance the hold is about is reported in the detail — unlike the event
//!    announcing a completed step, which names the instance that moved beside the group.
//! 3. A hook that would stand with a notification target and NO role is refused — Auto Scaling
//!    publishes to that target under "the ARN of the IAM role that allows the Auto Scaling
//!    group to publish to the specified notification target" (same shape, `RoleARN`), so there
//!    would be no role to publish under at all — with `ValidationError` and no hook stored,
//!    while the identical call carrying a role is served. The rows span both doors that write
//!    a hook (the put and the group create), a create and an update, the role the request
//!    carries and the one the stored hook carries, and the empty value that clears a target.
//!
//! EventBridge, Amazon SQS, Amazon SNS and IAM are mounted BESIDE Auto Scaling and Amazon EC2
//! on the SAME engine, so every delivery travels the real in-process callback to a real queue
//! or topic: nothing here reads the publisher's own state.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_autoscaling_autoscaling_2011_01_01 as autoscaling;
use service_com_amazonaws_ec2_amazonec2 as ec2_service;
use service_com_amazonaws_iam_awsidentitymanagementv20100508 as iam_service;

use crate::support::{
    borrowed, create_launch_template, form_encode, iam_query, json_rpc, p, query, seed_subnets,
    tag_value, tag_values, xml_unescape, REGION,
};

/// The two transitions a hook can be created for, written out here (and not taken from the
/// crate) so a wrong constant in the implementation cannot make a row pass. From the model's
/// own documentation for `PutLifecycleHookType$LifecycleTransition`.
const LAUNCHING: &str = "autoscaling:EC2_INSTANCE_LAUNCHING";
const TERMINATING: &str = "autoscaling:EC2_INSTANCE_TERMINATING";

/// The `source` every event of this service carries, and the `detail-type` the event
/// announcing a held LAUNCH carries.
const EVENT_SOURCE: &str = "aws.autoscaling";
const LAUNCH_LIFECYCLE_ACTION: &str = "EC2 Instance-launch Lifecycle Action";

/// The `LifecycleState` values a held instance is reported in, spelled as the model's own
/// `com.amazonaws.autoscaling#LifecycleState` enum does.
const PENDING_WAIT: &str = "Pending:Wait";
const TERMINATING_WAIT: &str = "Terminating:Wait";
const IN_SERVICE: &str = "InService";

/// The two ends of the move an instance of a group makes.
const ENDPOINT_EC2: &str = "EC2";
const ENDPOINT_GROUP: &str = "AutoScalingGroup";

/// The `Service` every notification of this service names itself by.
const NOTIFICATION_SERVICE: &str = "AWS Auto Scaling";

/// The result a callback carries to let the held transition carry on ("Valid values: CONTINUE
/// | ABANDON").
const CONTINUE: &str = "CONTINUE";

/// The result every hook here defaults to, and the heartbeat it is given: far longer than any
/// row waits, so no row has its own deadline resolve the hold underneath it.
const ABANDON: &str = "ABANDON";
const HEARTBEAT_TIMEOUT: &str = "600";

/// How long a `LifecycleActionToken` is: `@length(min: 36, max: 36)` on the model's own
/// `LifecycleActionToken` shape.
const TOKEN_LENGTH: usize = 36;

/// The launch source every group here launches from, created over Amazon EC2's own wire
/// because an instance is only launched from a template that can produce one.
const TEMPLATE: &str = "lt-hook-target-notifications";

/// The hook every row of the delivery table stores.
const HOOK: &str = "to-the-target";

/// The rule that delivers every event of this service to the bus queue.
const RULE: &str = "autoscaling-hook-target-events";

/// The API version an Amazon SNS awsQuery client sends.
const SNS_API_VERSION: &str = "2010-03-31";

/// How often a poll looks again.
const POLL: Duration = Duration::from_millis(25);

/// How long a poll keeps trying before it gives up: the lifecycle span this service owes a
/// transition with ample margin for a loaded test machine. A poll waits for the CONDITION and
/// returns as soon as it holds, so the margin costs nothing when the delivery is prompt.
fn budget() -> Duration {
    autoscaling::state::LIFECYCLE_TRANSITION + Duration::from_secs(90)
}

/// The whole message a request that would leave a hook standing with a notification target
/// and no role is refused with. Spelled out here rather than taken from the crate, so the
/// assertion does not take the handler's own word for the sentence.
const ROLE_REQUIRED_MESSAGE: &str =
    "'RoleARN' parameter required when 'NotificationTargetARN' parameter is specified";

/// One emulator: Auto Scaling, Amazon EC2, EventBridge, Amazon SQS, Amazon SNS and IAM over
/// ONE shared engine — every service a delivery of this suite travels through.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(autoscaling::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(ec2_service::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(iam_service::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(
        service_com_amazonaws_eventbridge_awsevents::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_sns_amazonsimplenotificationservice::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        Arc::clone(&engine),
    ));
    (router, engine)
}

/// One Amazon SQS call, which must succeed.
async fn sqs(router: &MultiServiceRouter, case: &str, operation: &str, body: Value) -> Value {
    let (status, parsed) = json_rpc(router, "sqs", "AmazonSQS", "1.0", operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: SQS {operation} expected 200, got {status}: {parsed}"
    );
    parsed
}

/// One EventBridge call, which must succeed.
async fn events(router: &MultiServiceRouter, case: &str, operation: &str, body: Value) -> Value {
    let (status, parsed) = json_rpc(router, "events", "AWSEvents", "1.1", operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: EventBridge {operation} expected 200, got {status}: {parsed}"
    );
    parsed
}

/// One awsQuery form call against Amazon SNS, which must succeed.
async fn sns(router: &MultiServiceRouter, case: &str, action: &str, params: &[(&str, &str)]) -> String {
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

/// Create the queue `name` through Amazon SQS's own wire, granting `principal` the send a
/// delivery by that service principal makes.
async fn given_queue(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    principal: Option<&str>,
) -> Queue {
    let created = sqs(router, case, "CreateQueue", json!({ "QueueName": name })).await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueUrl in {created}"))
        .to_string();
    let attributes = sqs(
        router,
        case,
        "GetQueueAttributes",
        json!({ "QueueUrl": url, "AttributeNames": ["QueueArn"] }),
    )
    .await;
    let arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueArn in {attributes}"))
        .to_string();
    if let Some(principal) = principal {
        let policy = json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Principal": { "Service": principal },
                "Action": "sqs:SendMessage",
                "Resource": arn,
            }],
        })
        .to_string();
        sqs(
            router,
            case,
            "SetQueueAttributes",
            json!({ "QueueUrl": url, "Attributes": { "Policy": policy } }),
        )
        .await;
    }
    Queue { url, arn }
}

/// Create the topic `name` with a queue of this emulator subscribed to it, so a publish to the
/// topic is observed where a client observes it. Answers the topic's ARN and that queue.
async fn given_topic_with_subscriber(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
) -> (String, Queue) {
    let created = sns(router, case, "CreateTopic", &[("Name", name)]).await;
    let topic_arn = tag_value(&created, "TopicArn");
    assert!(
        !topic_arn.is_empty(),
        "case {case:?}: CreateTopic must report the topic's ARN, got {created}"
    );
    let queue = given_queue(router, case, name, Some("sns.amazonaws.com")).await;
    sns(
        router,
        case,
        "Subscribe",
        &[
            ("TopicArn", &topic_arn),
            ("Protocol", "sqs"),
            ("Endpoint", &queue.arn),
        ],
    )
    .await;
    (topic_arn, queue)
}

/// Create the IAM role `role_name`, trusted by this service's own principal and allowed to
/// publish a notification to either kind of target. Answers the ARN IAM ITSELF reports for it.
async fn given_role(router: &MultiServiceRouter, case: &str, role_name: &str) -> String {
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

/// Create one group with `desired` capacity, carrying `extra` request members, and answer the
/// status and body the create was answered with — the pairing table reads a refusal off it.
async fn given_group(
    router: &MultiServiceRouter,
    name: &str,
    subnet: &str,
    desired: i32,
    extra: &[(String, String)],
) -> (u16, String) {
    let mut params = vec![
        p("AutoScalingGroupName", name),
        p("MinSize", "0"),
        p("MaxSize", "2"),
        p("DesiredCapacity", desired.to_string()),
        p("LaunchTemplate.LaunchTemplateName", TEMPLATE),
        p("VPCZoneIdentifier", subnet),
    ];
    params.extend_from_slice(extra);
    query(router, "CreateAutoScalingGroup", &borrowed(&params)).await
}

/// Post one `PutLifecycleHook` carrying `members` beyond the two names, and answer its status,
/// wire error code and message.
async fn put_hook(
    router: &MultiServiceRouter,
    group: &str,
    hook: &str,
    members: &[(String, String)],
) -> (u16, String, String) {
    let mut params = vec![
        p("AutoScalingGroupName", group),
        p("LifecycleHookName", hook),
    ];
    params.extend_from_slice(members);
    let (status, body) = query(router, "PutLifecycleHook", &borrowed(&params)).await;
    (
        status,
        tag_value(&body, "Code"),
        xml_unescape(&tag_value(&body, "Message")),
    )
}

/// Ask `group` for `desired` capacity, which must be accepted.
async fn set_desired_capacity(router: &MultiServiceRouter, case: &str, group: &str, desired: i32) {
    let params = vec![
        p("AutoScalingGroupName", group),
        p("DesiredCapacity", desired.to_string()),
    ];
    let (status, body) = query(router, "SetDesiredCapacity", &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: SetDesiredCapacity expected 200, got {status}: {body}"
    );
}

/// Complete the held action `token` of `group`'s hook with [`CONTINUE`].
async fn complete(router: &MultiServiceRouter, case: &str, group: &str, hook: &str, token: &str) {
    let params = vec![
        p("AutoScalingGroupName", group),
        p("LifecycleHookName", hook),
        p("LifecycleActionToken", token),
        p("LifecycleActionResult", CONTINUE),
    ];
    let (status, body) = query(router, "CompleteLifecycleAction", &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CompleteLifecycleAction expected 200, got {status}: {body}"
    );
}

/// The `LifecycleState` the group reports for each instance it holds, and the ids beside them.
async fn reported(router: &MultiServiceRouter, case: &str, group: &str) -> (Vec<String>, Vec<String>) {
    let (status, body) = query(
        router,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", group)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeAutoScalingGroups expected 200, got {status}: {body}"
    );
    (
        tag_values(&body, "LifecycleState"),
        tag_values(&body, "InstanceId"),
    )
}

/// Look at the group until it reports exactly `count` instances, every one of them in
/// `expected`; answers their ids.
async fn poll_states(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    expected: &str,
    count: usize,
) -> Vec<String> {
    let deadline = Instant::now() + budget();
    loop {
        let (states, ids) = reported(router, case, group).await;
        if states.len() == count && states.iter().all(|state| state == expected) {
            return ids;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the group must report {count} instance(s) in {expected:?}, got \
             {states:?}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// Look at the group until it reports no instance at all.
async fn poll_empty(router: &MultiServiceRouter, case: &str, group: &str) {
    let deadline = Instant::now() + budget();
    loop {
        let (states, _) = reported(router, case, group).await;
        if states.is_empty() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the group must report no instance, got {states:?}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// The names `DescribeAutoScalingGroups` reports for the group `name` — empty when this
/// service holds no group of that name.
async fn reported_group_names(router: &MultiServiceRouter, case: &str, name: &str) -> Vec<String> {
    let (status, body) = query(
        router,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", name)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeAutoScalingGroups expected 200, got {status}: {body}"
    );
    tag_values(&body, "AutoScalingGroupName")
}

/// The ARN `DescribeAutoScalingGroups` reports for the group `name`.
async fn group_arn(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let (status, body) = query(
        router,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", name)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeAutoScalingGroups expected 200, got {status}: {body}"
    );
    let arn = tag_value(&body, "AutoScalingGroupARN");
    assert!(
        !arn.is_empty(),
        "case {case:?}: the group {name:?} must report its ARN, got {body}"
    );
    arn
}

/// The `NotificationTargetARN` the group's own reader reports for the hook `hook`, and `None`
/// when it reports no such hook at all.
async fn stored_target(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    hook: &str,
) -> Option<String> {
    let (status, body) = query(
        router,
        "DescribeLifecycleHooks",
        &[
            ("AutoScalingGroupName", group),
            ("LifecycleHookNames.member.1", hook),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeLifecycleHooks expected 200, got {status}: {body}"
    );
    let reported = tag_value(&body, "LifecycleHookName");
    if reported.is_empty() {
        return None;
    }
    Some(tag_value(&body, "NotificationTargetARN"))
}

/// Everything waiting on the queue right now, each read as the document Auto Scaling
/// published — out of the Amazon SNS envelope when it arrived through a topic.
async fn drain(router: &MultiServiceRouter, case: &str, queue: &Queue) -> Vec<Value> {
    let received = sqs(
        router,
        case,
        "ReceiveMessage",
        json!({ "QueueUrl": queue.url, "MaxNumberOfMessages": 10 }),
    )
    .await;
    received["Messages"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|message| {
            let body: Value = serde_json::from_str(message["Body"].as_str().unwrap_or_default())
                .unwrap_or(Value::Null);
            // A delivery through a topic arrives inside the SNS envelope, whose `Message`
            // carries the document; one straight to the queue IS the document.
            match body["Message"].as_str() {
                Some(nested) => serde_json::from_str(nested).unwrap_or(body),
                None => body,
            }
        })
        .collect()
}

/// Poll `queue` — and ONLY the queue — until it has delivered a document whose `member` is
/// `value`, or the budget runs out; answer that document.
///
/// Nothing in this loop calls Auto Scaling, which is the point: a client woken by a lifecycle
/// hook makes no further call to the service that publishes. Everything drained goes into
/// `buffer`, so a document that arrives while another is being waited for is kept.
async fn await_message(
    router: &MultiServiceRouter,
    case: &str,
    queue: &Queue,
    member: &str,
    value: &str,
    buffer: &mut Vec<Value>,
) -> Value {
    let deadline = Instant::now() + budget();
    loop {
        buffer.extend(drain(router, case, queue).await);
        if let Some(found) = buffer.iter().find(|document| document[member] == json!(value)) {
            return found.clone();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected one document carrying {member} == {value:?}, got {buffer:?}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// Poll the bus queue until one envelope of `detail_type` has been delivered.
async fn await_event(
    router: &MultiServiceRouter,
    case: &str,
    queue: &Queue,
    detail_type: &str,
    buffer: &mut Vec<Value>,
) -> Value {
    let deadline = Instant::now() + budget();
    loop {
        buffer.extend(drain(router, case, queue).await);
        if let Some(found) = buffer
            .iter()
            .find(|event| event["detail-type"] == json!(detail_type))
        {
            return found.clone();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected one {detail_type} envelope, got {buffer:?}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// The text of `member` in a delivered document.
fn text(case: &str, document: &Value, member: &str) -> String {
    document[member]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no {member} in {document}"))
        .to_string()
}

/// Assert `token` has the shape the model gives a `LifecycleActionToken`: the 36-character
/// UUID form, which is the only thing a client can address the action by.
fn assert_token_shape(case: &str, token: &str) {
    assert_eq!(
        token.len(),
        TOKEN_LENGTH,
        "case {case:?}: expected a {TOKEN_LENGTH}-character token, got {token:?}"
    );
    let dashes: Vec<usize> = token
        .char_indices()
        .filter(|(_, character)| *character == '-')
        .map(|(index, _)| index)
        .collect();
    assert_eq!(
        dashes,
        vec![8, 13, 18, 23],
        "case {case:?}: expected the UUID grouping, got {token:?}"
    );
    assert!(
        token
            .chars()
            .all(|character| character == '-' || character.is_ascii_hexdigit()),
        "case {case:?}: expected hexadecimal digits, got {token:?}"
    );
}

/// Which service holds the target of a row's hook.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TargetKind {
    /// An Amazon SQS queue, named directly.
    Queue,
    /// An Amazon SNS topic, with a queue of this emulator subscribed to it.
    Topic,
}

/// One row of the delivery table.
struct Row {
    case: &'static str,
    /// Which transition the hook holds.
    transition: &'static str,
    /// Which service holds its notification target.
    target: TargetKind,
    /// The hook's `NotificationMetadata`, or `None` for a hook carrying none.
    metadata: Option<&'static str>,
}

/// RULE: a hook standing with a notification target receives, at that target, a message
/// carrying the hold it has just taken — the token, the group, the hook, the instance, the
/// transition, its own metadata and the two ends of the move — for every transition it holds
/// and whichever service holds the target; and the token in that message completes the action.
#[tokio::test]
async fn a_held_transition_is_delivered_to_the_hooks_notification_target() {
    let rows = [
        Row {
            case: "a launch held, delivered to a queue named directly",
            transition: LAUNCHING,
            target: TargetKind::Queue,
            metadata: Some("bootstrap=yes"),
        },
        Row {
            case: "a launch held, delivered to a topic a queue is subscribed to",
            transition: LAUNCHING,
            target: TargetKind::Topic,
            metadata: None,
        },
        Row {
            case: "a termination held, delivered to a queue named directly",
            transition: TERMINATING,
            target: TargetKind::Queue,
            metadata: Some("drain=yes"),
        },
    ];

    for row in rows {
        let case = row.case;
        let (router, engine) = emulator();
        create_launch_template(&router, TEMPLATE).await;
        let subnet = seed_subnets(&engine, 1)
            .first()
            .expect("one seeded subnet")
            .id
            .clone();
        let (target, observed) = match row.target {
            TargetKind::Queue => {
                let queue = given_queue(&router, case, "hook-target-q", None).await;
                (queue.arn.clone(), queue)
            }
            TargetKind::Topic => {
                let (topic, subscriber) =
                    given_topic_with_subscriber(&router, case, "hook-target-t").await;
                (topic, subscriber)
            }
        };
        let role = given_role(&router, case, "hook-target-role").await;

        // A LAUNCH hook is put on an empty group and the capacity raised; a TERMINATION hook on
        // a group whose member is already in service, and the capacity dropped. Either way the
        // hook is stored before the transition it holds is asked for.
        let group = "hook-target-group";
        let launching = row.transition == LAUNCHING;
        let (status, body) = given_group(&router, group, &subnet, i32::from(!launching), &[]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateAutoScalingGroup expected 200, got {status}: {body}"
        );
        if !launching {
            poll_states(&router, case, group, IN_SERVICE, 1).await;
        }
        let mut members = vec![
            p("LifecycleTransition", row.transition),
            p("NotificationTargetARN", target.clone()),
            p("RoleARN", role),
            p("HeartbeatTimeout", HEARTBEAT_TIMEOUT),
            p("DefaultResult", ABANDON),
        ];
        if let Some(metadata) = row.metadata {
            members.push(p("NotificationMetadata", metadata));
        }
        let (status, code, message) = put_hook(&router, group, HOOK, &members).await;
        assert_eq!(
            status, 200,
            "case {case:?}: PutLifecycleHook expected 200, got {status} {code:?}: {message:?}"
        );
        set_desired_capacity(&router, case, group, i32::from(launching)).await;

        // The instance is HELD: the group reports it in the wait state of the transition, and
        // the target has the message for that hold.
        let wait_state = if launching {
            PENDING_WAIT
        } else {
            TERMINATING_WAIT
        };
        let held = poll_states(&router, case, group, wait_state, 1).await;
        let instance_id = held
            .first()
            .unwrap_or_else(|| panic!("case {case:?}: the held group must report its instance"))
            .clone();
        let mut buffer = Vec::new();
        let document = await_message(
            &router,
            case,
            &observed,
            "LifecycleTransition",
            row.transition,
            &mut buffer,
        )
        .await;

        let (origin, destination) = if launching {
            (ENDPOINT_EC2, ENDPOINT_GROUP)
        } else {
            (ENDPOINT_GROUP, ENDPOINT_EC2)
        };
        let expected: &[(&str, &str)] = &[
            ("AutoScalingGroupName", group),
            ("LifecycleHookName", HOOK),
            ("EC2InstanceId", &instance_id),
            ("LifecycleTransition", row.transition),
            ("Origin", origin),
            ("Destination", destination),
            ("Service", NOTIFICATION_SERVICE),
            ("AccountId", ::engine::emulator_account_id()),
        ];
        for (member, value) in expected {
            let actual = &document[member];
            assert_eq!(
                actual,
                &json!(value),
                "case {case:?}: expected {member} == {value:?}, got {actual:?} in {document}"
            );
        }
        for member in ["RequestId", "Time"] {
            let actual = document[member].as_str().unwrap_or_default();
            assert!(
                !actual.is_empty(),
                "case {case:?}: expected a {member} in {document}, got {actual:?}"
            );
        }
        let metadata = document["NotificationMetadata"].as_str();
        assert_eq!(
            metadata,
            row.metadata,
            "case {case:?}: expected NotificationMetadata {:?}, got {metadata:?} in {document}",
            row.metadata
        );

        // The token the message carried is the one the action is completed with, and the
        // transition then carries on: a launch comes into service, a termination leaves.
        let token = text(case, &document, "LifecycleActionToken");
        assert_token_shape(case, &token);
        complete(&router, case, group, HOOK, &token).await;
        if launching {
            poll_states(&router, case, group, IN_SERVICE, 1).await;
        } else {
            poll_empty(&router, case, group).await;
        }
    }
}

/// RULE: the message the hook's target receives and the EventBridge event announcing the same
/// wait state report ONE hold — every member they share carries the same value — so a client
/// watching either channel completes the action with the same token.
#[tokio::test]
async fn the_target_message_and_the_bus_event_report_one_hold() {
    let case = "a launch held by a hook with a queue target, watched on both channels";
    let (router, engine) = emulator();
    create_launch_template(&router, TEMPLATE).await;
    let subnet = seed_subnets(&engine, 1)
        .first()
        .expect("one seeded subnet")
        .id
        .clone();
    let hook_queue = given_queue(&router, case, "hook-both-q", None).await;
    let bus_queue = given_queue(&router, case, "hook-both-bus-q", Some("events.amazonaws.com")).await;
    let role = given_role(&router, case, "hook-both-role").await;

    // ONE rule for every event of this service: which step an envelope reports is read off the
    // envelope, not off which rule delivered it.
    events(
        &router,
        case,
        "PutRule",
        json!({
            "Name": RULE,
            "EventPattern": json!({ "source": [EVENT_SOURCE] }).to_string(),
            "State": "ENABLED",
        }),
    )
    .await;
    let targeted = events(
        &router,
        case,
        "PutTargets",
        json!({ "Rule": RULE, "Targets": [{ "Id": "sqs-target", "Arn": bus_queue.arn }] }),
    )
    .await;
    assert_eq!(
        targeted["FailedEntryCount"],
        json!(0),
        "case {case:?}: PutTargets reported a failed entry: {targeted}"
    );

    let group = "hook-both-group";
    let (status, body) = given_group(&router, group, &subnet, 0, &[]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateAutoScalingGroup expected 200, got {status}: {body}"
    );
    let (status, code, message) = put_hook(
        &router,
        group,
        HOOK,
        &[
            p("LifecycleTransition", LAUNCHING),
            p("NotificationTargetARN", hook_queue.arn.clone()),
            p("RoleARN", role),
            p("HeartbeatTimeout", HEARTBEAT_TIMEOUT),
            p("DefaultResult", ABANDON),
            p("NotificationMetadata", "both=yes"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutLifecycleHook expected 200, got {status} {code:?}: {message:?}"
    );
    set_desired_capacity(&router, case, group, 1).await;

    let mut target_buffer = Vec::new();
    let document = await_message(
        &router,
        case,
        &hook_queue,
        "LifecycleTransition",
        LAUNCHING,
        &mut target_buffer,
    )
    .await;
    let mut bus_buffer = Vec::new();
    let envelope = await_event(
        &router,
        case,
        &bus_queue,
        LAUNCH_LIFECYCLE_ACTION,
        &mut bus_buffer,
    )
    .await;
    assert_eq!(
        envelope["source"],
        json!(EVENT_SOURCE),
        "case {case:?}: the event must come from this service's own source, got {envelope}"
    );
    // The envelope names the GROUP alone: the instance the hold is about is reported in the
    // detail, not as a resource of the event.
    assert_eq!(
        envelope["resources"],
        json!([group_arn(&router, case, group).await]),
        "case {case:?}: the event must name the group alone in resources, got {envelope}"
    );
    let detail = &envelope["detail"];
    for member in [
        "LifecycleActionToken",
        "AutoScalingGroupName",
        "LifecycleHookName",
        "EC2InstanceId",
        "LifecycleTransition",
        "NotificationMetadata",
        "Origin",
        "Destination",
    ] {
        let from_target = &document[member];
        let from_bus = &detail[member];
        assert_eq!(
            from_target, from_bus,
            "case {case:?}: the two reports of one hold must agree on {member}, got \
             {from_target:?} at the target and {from_bus:?} on the bus"
        );
        assert!(
            !from_bus.is_null(),
            "case {case:?}: expected a {member} in {envelope}"
        );
    }

    let token = text(case, &document, "LifecycleActionToken");
    assert_token_shape(case, &token);
    complete(&router, case, group, HOOK, &token).await;
    poll_states(&router, case, group, IN_SERVICE, 1).await;
}

/// How a row of the pairing table writes its hook.
enum Door {
    /// `PutLifecycleHook`, with the members the row names.
    Put {
        hook: &'static str,
        transition: bool,
        target: Option<Target>,
        role: bool,
    },
    /// `CreateAutoScalingGroup`, carrying one lifecycle hook specification.
    Create {
        group: &'static str,
        target: Option<Target>,
        role: bool,
    },
}

/// Which notification target a row names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    /// The queue the hook would notify.
    Queue,
    /// The empty value, which "overrides the current ARN"
    /// (`PutLifecycleHookType$NotificationTargetARN`), leaving the hook with no target.
    Cleared,
}

/// RULE: a request that would leave a lifecycle hook standing with a notification target and
/// no role to publish to it under is refused with `ValidationError` and the pairing sentence,
/// and stores nothing; one whose hook stands with both — the role in the request or the role
/// the stored hook already carries — is served.
#[tokio::test]
async fn a_hook_standing_with_a_notification_target_needs_a_role() {
    let case = "the pairing table";
    let (router, engine) = emulator();
    create_launch_template(&router, TEMPLATE).await;
    let subnet = seed_subnets(&engine, 1)
        .first()
        .expect("one seeded subnet")
        .id
        .clone();
    let queue = given_queue(&router, case, "hook-pairing-q", None).await;
    let role = given_role(&router, case, "hook-pairing-role").await;
    let group = "hook-pairing-group";
    let (status, body) = given_group(&router, group, &subnet, 0, &[]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateAutoScalingGroup expected 200, got {status}: {body}"
    );

    let rows: &[(&str, Door, bool)] = &[
        (
            "a create naming a target and no role",
            Door::Put {
                hook: "unpaired",
                transition: true,
                target: Some(Target::Queue),
                role: false,
            },
            true,
        ),
        (
            "the identical create carrying the role",
            Door::Put {
                hook: "paired",
                transition: true,
                target: Some(Target::Queue),
                role: true,
            },
            false,
        ),
        (
            "a create naming neither half of the pair",
            Door::Put {
                hook: "no-target",
                transition: true,
                target: None,
                role: false,
            },
            false,
        ),
        (
            "an update naming a target on a hook that already carries a role",
            Door::Put {
                hook: "paired",
                transition: false,
                target: Some(Target::Queue),
                role: false,
            },
            false,
        ),
        (
            "an update naming a target on a hook that carries no role",
            Door::Put {
                hook: "no-target",
                transition: false,
                target: Some(Target::Queue),
                role: false,
            },
            true,
        ),
        (
            "an update clearing the target of a hook that carries no role",
            Door::Put {
                hook: "no-target",
                transition: false,
                target: Some(Target::Cleared),
                role: false,
            },
            false,
        ),
        (
            "a group create whose hook specification names a target and no role",
            Door::Create {
                group: "hook-pairing-unpaired-group",
                target: Some(Target::Queue),
                role: false,
            },
            true,
        ),
        (
            "the identical group create carrying the role",
            Door::Create {
                group: "hook-pairing-paired-group",
                target: Some(Target::Queue),
                role: true,
            },
            false,
        ),
    ];

    for (case, door, refused) in rows {
        let target = |named: Option<Target>| match named {
            Some(Target::Queue) => Some(queue.arn.clone()),
            Some(Target::Cleared) => Some(String::new()),
            None => None,
        };
        let (status, code, message, stored) = match door {
            Door::Put {
                hook,
                transition,
                target: named,
                role: carries_role,
            } => {
                let mut members = Vec::new();
                if *transition {
                    members.push(p("LifecycleTransition", LAUNCHING));
                }
                if let Some(value) = target(*named) {
                    members.push(p("NotificationTargetARN", value));
                }
                if *carries_role {
                    members.push(p("RoleARN", role.clone()));
                }
                let (status, code, message) = put_hook(&router, group, hook, &members).await;
                let stored = stored_target(&router, case, group, hook).await;
                (status, code, message, stored)
            }
            Door::Create {
                group: name,
                target: named,
                role: carries_role,
            } => {
                let hook = "specified";
                let mut extra = vec![
                    p("LifecycleHookSpecificationList.member.1.LifecycleHookName", hook),
                    p(
                        "LifecycleHookSpecificationList.member.1.LifecycleTransition",
                        LAUNCHING,
                    ),
                ];
                if let Some(value) = target(*named) {
                    extra.push(p(
                        "LifecycleHookSpecificationList.member.1.NotificationTargetARN",
                        value,
                    ));
                }
                if *carries_role {
                    extra.push(p(
                        "LifecycleHookSpecificationList.member.1.RoleARN",
                        role.clone(),
                    ));
                }
                let (status, body) = given_group(&router, name, &subnet, 0, &extra).await;
                // A refused create leaves no group at all, which is the strongest thing to
                // assert about it: the hook it carried has nowhere to be stored.
                let groups = reported_group_names(&router, case, name).await;
                assert_eq!(
                    groups.is_empty(),
                    *refused,
                    "case {case:?}: expected the group {name:?} to be {}, got {groups:?}",
                    if *refused { "absent" } else { "created" }
                );
                let stored = stored_target(&router, case, name, hook).await;
                (
                    status,
                    tag_value(&body, "Code"),
                    xml_unescape(&tag_value(&body, "Message")),
                    stored,
                )
            }
        };
        if *refused {
            assert_eq!(
                (status, code.as_str()),
                (400, "ValidationError"),
                "case {case:?}: expected a 400 ValidationError, got {status} {code:?}: {message:?}"
            );
            assert_eq!(
                message, ROLE_REQUIRED_MESSAGE,
                "case {case:?}: expected the pairing sentence, got {message:?}"
            );
            assert!(
                stored.as_deref().is_none_or(str::is_empty),
                "case {case:?}: a refused request must leave no hook standing with a target, got \
                 {stored:?}"
            );
        } else {
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200, got {status} {code:?}: {message:?}"
            );
            let expected = target_of_accepted(&queue.arn, door);
            assert_eq!(
                stored.as_deref(),
                Some(expected.as_str()),
                "case {case:?}: the stored hook must carry the target the request leaves it \
                 with, got {stored:?}"
            );
        }
    }
}

/// The `NotificationTargetARN` an accepted row leaves its hook standing with: the queue it
/// named, or none at all for a row that named no target or cleared it.
fn target_of_accepted(queue_arn: &str, door: &Door) -> String {
    let named = match door {
        Door::Put { target, .. } | Door::Create { target, .. } => *target,
    };
    match named {
        Some(Target::Queue) => queue_arn.to_string(),
        Some(Target::Cleared) | None => String::new(),
    }
}

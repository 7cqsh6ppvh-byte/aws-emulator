// SPDX-License-Identifier: CC0-1.0

//! A group's Amazon SNS notifications reach a client that reads its queue the way a consumer
//! in the field does: with Amazon SQS's LONGEST long poll, one call at a time, making no
//! further Auto Scaling or Amazon SNS call while it waits.
//!
//! The RULE under test: **an Auto Scaling group configured with
//! `PutNotificationConfiguration` publishes each event type that configuration names onto the
//! topic it names** — the configuration itself as `autoscaling:TEST_NOTIFICATION` the moment it
//! is stored, and every instance the group launches or terminates as
//! `autoscaling:EC2_INSTANCE_LAUNCH` / `autoscaling:EC2_INSTANCE_TERMINATE`, naming the
//! instance the group moved — and a message published onto a topic reaches the queue
//! subscribed to it whether the consumer is already polling or polls afterwards.
//!
//! [`crate::asg_notifications_for_an_endpoint_addressed_client`] pins the same rule for a
//! client that reads its queue with repeated SHORT polls. This leg is the configuration a
//! consumer written against the API's own guidance is in — "the `WaitTimeSeconds` parameter
//! enables long-poll support […] if a message is available, the call returns sooner than
//! `WaitTimeSeconds`" (`ReceiveMessageRequest$WaitTimeSeconds`) — so each look here is ONE
//! 20-second receive, the longest Amazon SQS admits, and a notification published while that
//! receive is in flight has to end it. A delivery that is only found by a client that keeps
//! asking is a failure a test reports rather than one only a long-polling client sees.
//!
//! The capacity doors this leg spans are the two a group has: the capacity its CREATE asked
//! for, which launches before any other call is made, and a later `SetDesiredCapacity` up and
//! back down. Every wait is on a CONDITION under a generous deadline; nothing here asserts how
//! fast the emulator answers.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::Started;
use crate::query_wire::{block_of, element, elements, form_encode, members_of};

/// The three event types this leg configures and reads, spelled out here rather than imported
/// from the service crate, so a wrong constant in the implementation cannot make it pass.
const TEST_NOTIFICATION: &str = "autoscaling:TEST_NOTIFICATION";
const INSTANCE_LAUNCH: &str = "autoscaling:EC2_INSTANCE_LAUNCH";
const INSTANCE_TERMINATE: &str = "autoscaling:EC2_INSTANCE_TERMINATE";

/// The `LifecycleState` of a group member that has come into service.
const IN_SERVICE: &str = "InService";

/// The published Systems Manager alias a client reads the current Amazon Linux image id from,
/// which is how a client that pins no image id writes a launch template.
const IMAGE_ALIAS: &str = "/aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64";

/// The longest wait one `ReceiveMessage` may ask for: "Valid values: 1 to 20"
/// (`ReceiveMessageRequest$WaitTimeSeconds`). What a consumer written for long polling sends,
/// and what every look below is made with.
const LONGEST_LONG_POLL: i64 = 20;

/// How long any one condition is waited for, and how often a condition that is not read
/// through a long poll is looked at. Generous next to the span this emulator takes to settle a
/// capacity change, because what is waited for is the CONDITION and this is only the backstop
/// that turns a state which never arrives into a failed assertion.
const DEADLINE: Duration = Duration::from_secs(60);
const LOOK_INTERVAL: Duration = Duration::from_millis(200);

/// One form-wire (`awsQuery` / `ec2Query`) call that must answer 200.
fn form_call(
    emulator: &Started,
    case: &str,
    signing_name: &str,
    version: &str,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    let mut body = format!("Action={action}&Version={version}");
    for (key, value) in params {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let (status, text) = emulator
        .call_at(
            &emulator.authority(),
            signing_name,
            "POST",
            "/",
            &[("content-type", "application/x-www-form-urlencoded")],
            body.into_bytes(),
        )
        .unwrap_or_else(|error| panic!("case {case:?}: {signing_name} {action}: {error}"));
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {signing_name} {action}, got {status} with \
         {text}; the log:\n{}",
        emulator.log()
    );
    text
}

/// One Auto Scaling call that must answer 200.
fn autoscaling(emulator: &Started, case: &str, action: &str, params: &[(&str, &str)]) -> String {
    form_call(emulator, case, "autoscaling", "2011-01-01", action, params)
}

/// One Amazon EC2 call that must answer 200.
fn ec2(emulator: &Started, case: &str, action: &str, params: &[(&str, &str)]) -> String {
    form_call(emulator, case, "ec2", "2016-11-15", action, params)
}

/// One Amazon SNS call that must answer 200.
fn sns(emulator: &Started, case: &str, action: &str, params: &[(&str, &str)]) -> String {
    form_call(emulator, case, "sns", "2010-03-31", action, params)
}

/// One `X-Amz-Target` RPC call that must answer 200.
fn rpc(emulator: &Started, case: &str, signing_name: &str, target: &str, body: &Value) -> Value {
    let (status, text) = emulator
        .call_at(
            &emulator.authority(),
            signing_name,
            "POST",
            "/",
            &[
                ("content-type", "application/x-amz-json-1.0"),
                ("x-amz-target", target),
            ],
            body.to_string().into_bytes(),
        )
        .unwrap_or_else(|error| panic!("case {case:?}: {target}: {error}"));
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {target}, got {status} with {text}; the log:\n{}",
        emulator.log()
    );
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// One Amazon SQS call that must answer 200.
fn sqs(emulator: &Started, case: &str, operation: &str, body: &Value) -> Value {
    rpc(
        emulator,
        case,
        "sqs",
        &format!("AmazonSQS.{operation}"),
        body,
    )
}

/// The image id the published alias resolves to, read the way a client reads it.
fn published_image_id(emulator: &Started, case: &str) -> String {
    let (status, text) = emulator
        .call_at(
            &emulator.authority(),
            "ssm",
            "POST",
            "/",
            &[
                ("content-type", "application/x-amz-json-1.1"),
                ("x-amz-target", "AmazonSSM.GetParameter"),
            ],
            json!({"Name": IMAGE_ALIAS}).to_string().into_bytes(),
        )
        .unwrap_or_else(|error| panic!("case {case:?}: GetParameter: {error}"));
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from GetParameter, got {status} with {text}"
    );
    let answered: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    answered["Parameter"]["Value"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no published image id in {answered}"))
        .to_string()
}

/// A topic of this emulator with a queue of this emulator subscribed to it, the queue granting
/// the Amazon SNS service principal the send AWS documents for a subscribed queue, scoped to
/// that topic. Answers the topic's ARN and the queue's url.
fn given_topic_with_subscriber(emulator: &Started, case: &str, name: &str) -> (String, String) {
    let created = sqs(emulator, case, "CreateQueue", &json!({"QueueName": name}));
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueUrl in {created}"))
        .to_string();
    let attributes = sqs(
        emulator,
        case,
        "GetQueueAttributes",
        &json!({"QueueUrl": url, "AttributeNames": ["QueueArn"]}),
    );
    let queue_arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueArn in {attributes}"))
        .to_string();
    let topic = element(
        &sns(emulator, case, "CreateTopic", &[("Name", name)]),
        "TopicArn",
    );
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "AllowSNSDelivery",
            "Effect": "Allow",
            "Principal": {"Service": "sns.amazonaws.com"},
            "Action": "sqs:SendMessage",
            "Resource": queue_arn,
            "Condition": {"ArnEquals": {"aws:SourceArn": topic}},
        }],
    })
    .to_string();
    sqs(
        emulator,
        case,
        "SetQueueAttributes",
        &json!({"QueueUrl": url, "Attributes": {"Policy": policy}}),
    );
    sns(
        emulator,
        case,
        "Subscribe",
        &[
            ("TopicArn", &topic),
            ("Protocol", "sqs"),
            ("Endpoint", &queue_arn),
        ],
    );
    (topic, url)
}

/// ONE long-polling look at the queue at `url`: a single `ReceiveMessage` asking for the
/// longest wait Amazon SQS admits, which hands back `(the SNS envelope, the document it
/// carries)` per message and deletes what it hands over.
fn long_poll(emulator: &Started, case: &str, url: &str) -> Vec<(Value, Value)> {
    let received = sqs(
        emulator,
        case,
        "ReceiveMessage",
        &json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": 10,
            "WaitTimeSeconds": LONGEST_LONG_POLL,
        }),
    );
    let messages = received["Messages"].as_array().cloned().unwrap_or_default();
    let mut drained = Vec::with_capacity(messages.len());
    for message in &messages {
        let envelope: Value =
            serde_json::from_str(message["Body"].as_str().unwrap_or_default()).unwrap_or(Value::Null);
        let document = serde_json::from_str(envelope["Message"].as_str().unwrap_or_default())
            .unwrap_or_else(|_| envelope.clone());
        drained.push((envelope, document));
        if let Some(handle) = message["ReceiptHandle"].as_str() {
            sqs(
                emulator,
                case,
                "DeleteMessage",
                &json!({"QueueUrl": url, "ReceiptHandle": handle}),
            );
        }
    }
    drained
}

/// Long-poll the queue at `url` until one message carrying `event` has arrived, or the
/// deadline passes — the way a consumer waits for a notification: the CONDITION is the
/// message, and each look is one long poll rather than a sleep.
fn awaited_event(emulator: &Started, case: &str, url: &str, event: &str) -> Vec<(Value, Value)> {
    let giving_up_at = Instant::now() + DEADLINE;
    let mut arrived: Vec<(Value, Value)> = Vec::new();
    while arrived.is_empty() && Instant::now() < giving_up_at {
        arrived.extend(
            long_poll(emulator, case, url)
                .into_iter()
                .filter(|(_, document)| document["Event"] == json!(event)),
        );
    }
    arrived
}

/// The instance ids the group `name` reports in `LifecycleState` `state` right now.
fn group_instances_in(emulator: &Started, case: &str, name: &str, state: &str) -> Vec<String> {
    let described = autoscaling(
        emulator,
        case,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", name)],
    );
    let list = block_of(&described, "Instances").unwrap_or_default();
    members_of(list)
        .into_iter()
        .filter_map(|member| {
            let id = elements(member, "InstanceId").into_iter().next()?;
            let lifecycle = elements(member, "LifecycleState").into_iter().next()?;
            (lifecycle == state).then_some(id)
        })
        .collect()
}

/// Look again at the group until it reports `wanted` instances in `state`, or the deadline
/// passes.
fn awaited_instances_in(
    emulator: &Started,
    case: &str,
    name: &str,
    state: &str,
    wanted: usize,
) -> Vec<String> {
    let giving_up_at = Instant::now() + DEADLINE;
    loop {
        let held = group_instances_in(emulator, case, name, state);
        if held.len() >= wanted || Instant::now() >= giving_up_at {
            return held;
        }
        std::thread::sleep(LOOK_INTERVAL);
    }
}

/// The group's own scaling activity ids, which a published notification's `ActivityId` has to
/// be one of.
fn activity_ids(emulator: &Started, case: &str, name: &str) -> Vec<String> {
    elements(
        &autoscaling(
            emulator,
            case,
            "DescribeScalingActivities",
            &[("AutoScalingGroupName", name)],
        ),
        "ActivityId",
    )
}

#[test]
fn asg_notifications_reach_a_long_polling_client() {
    let case = "a group's notifications read with the longest long poll Amazon SQS admits";
    let emulator = Started::start();

    let (topic, queue) = given_topic_with_subscriber(&emulator, case, "long-poll-asg-notify");

    // The pipe is proved live before anything is asserted about Auto Scaling, and proved the
    // way everything below is read: one long poll, which a message published before it has to
    // answer at once.
    sns(
        &emulator,
        case,
        "Publish",
        &[("TopicArn", &topic), ("Message", "canary")],
    );
    let delivered = long_poll(&emulator, case, &queue);
    assert_eq!(
        delivered.len(),
        1,
        "case {case:?}: the canary published to {topic} must be handed to one long poll on its \
         subscribed queue, got {delivered:?}; the log:\n{}",
        emulator.log()
    );

    let vpc = element(
        &ec2(&emulator, case, "CreateVpc", &[("CidrBlock", "10.0.0.0/16")]),
        "vpcId",
    );
    let subnet = element(
        &ec2(
            &emulator,
            case,
            "CreateSubnet",
            &[("VpcId", &vpc), ("CidrBlock", "10.0.1.0/24")],
        ),
        "subnetId",
    );
    let image = published_image_id(&emulator, case);
    let template = "long-poll-asg-template";
    ec2(
        &emulator,
        case,
        "CreateLaunchTemplate",
        &[
            ("LaunchTemplateName", template),
            ("LaunchTemplateData.ImageId", &image),
            ("LaunchTemplateData.InstanceType", "t3.micro"),
        ],
    );

    let group = "long-poll-asg-group";
    autoscaling(
        &emulator,
        case,
        "CreateAutoScalingGroup",
        &[
            ("AutoScalingGroupName", group),
            ("MinSize", "0"),
            ("MaxSize", "1"),
            ("DesiredCapacity", "0"),
            ("LaunchTemplate.LaunchTemplateName", template),
            ("VPCZoneIdentifier", &subnet),
        ],
    );
    let arn = element(
        &autoscaling(
            &emulator,
            case,
            "DescribeAutoScalingGroups",
            &[("AutoScalingGroupNames.member.1", group)],
        ),
        "AutoScalingGroupARN",
    );

    // The configuration a client makes first, naming the confirmation alone.
    autoscaling(
        &emulator,
        case,
        "PutNotificationConfiguration",
        &[
            ("AutoScalingGroupName", group),
            ("TopicARN", &topic),
            ("NotificationTypes.member.1", TEST_NOTIFICATION),
        ],
    );
    let confirmations = awaited_event(&emulator, case, &queue, TEST_NOTIFICATION);
    assert_eq!(
        confirmations.len(),
        1,
        "case {case:?}: {topic} must receive one {TEST_NOTIFICATION} for the configuration, got \
         {confirmations:?}; the log:\n{}",
        emulator.log()
    );
    let (envelope, document) = &confirmations[0];
    assert_eq!(
        envelope["TopicArn"],
        json!(topic),
        "case {case:?}: the envelope must name the topic it was published to, got {envelope}"
    );
    assert_eq!(
        document["AutoScalingGroupName"],
        json!(group),
        "case {case:?}: the confirmation must name the group, got {document}"
    );
    assert_eq!(
        document["AutoScalingGroupARN"],
        json!(arn),
        "case {case:?}: the confirmation must name the group's ARN, got {document}"
    );

    // Then the configuration the lifecycle halves of this leg are read under, which REPLACES
    // the types the topic was configured with.
    autoscaling(
        &emulator,
        case,
        "PutNotificationConfiguration",
        &[
            ("AutoScalingGroupName", group),
            ("TopicARN", &topic),
            ("NotificationTypes.member.1", INSTANCE_LAUNCH),
            ("NotificationTypes.member.2", INSTANCE_TERMINATE),
        ],
    );

    autoscaling(
        &emulator,
        case,
        "SetDesiredCapacity",
        &[("AutoScalingGroupName", group), ("DesiredCapacity", "1")],
    );
    let launches = awaited_event(&emulator, case, &queue, INSTANCE_LAUNCH);
    assert_eq!(
        launches.len(),
        1,
        "case {case:?}: one {INSTANCE_LAUNCH} must reach {topic}, got {launches:?}; the log:\n{}",
        emulator.log()
    );
    let in_service = awaited_instances_in(&emulator, case, group, IN_SERVICE, 1);
    assert_eq!(
        in_service.len(),
        1,
        "case {case:?}: the group must report one {IN_SERVICE} instance, got {in_service:?}; the \
         log:\n{}",
        emulator.log()
    );
    assert_eq!(
        launches[0].1["EC2InstanceId"],
        json!(in_service[0]),
        "case {case:?}: the launch must name the instance the group holds, got {}",
        launches[0].1
    );

    autoscaling(
        &emulator,
        case,
        "SetDesiredCapacity",
        &[("AutoScalingGroupName", group), ("DesiredCapacity", "0")],
    );
    let terminations = awaited_event(&emulator, case, &queue, INSTANCE_TERMINATE);
    assert_eq!(
        terminations.len(),
        1,
        "case {case:?}: one {INSTANCE_TERMINATE} must reach {topic}, got {terminations:?}; the \
         log:\n{}",
        emulator.log()
    );
    assert_eq!(
        terminations[0].1["EC2InstanceId"],
        json!(in_service[0]),
        "case {case:?}: the termination must name the instance that left, got {}",
        terminations[0].1
    );

    // Each notification reports the activity the group's own log reports for that step.
    let activities = activity_ids(&emulator, case, group);
    for (step, notification) in [
        (INSTANCE_LAUNCH, &launches[0].1),
        (INSTANCE_TERMINATE, &terminations[0].1),
    ] {
        let activity = notification["ActivityId"].as_str().unwrap_or_default();
        assert!(
            activities.contains(&activity.to_string()),
            "case {case:?}: the {step} must name one of the group's activities; named \
             {activity:?}, logged {activities:?}"
        );
    }

    // The other capacity door: a group whose CREATE asks for an instance launches it with no
    // further call at all. Its launch happens before any configuration can name a topic for
    // it, so what this half reads is the instance the create produced.
    let created_group = "long-poll-asg-created-group";
    autoscaling(
        &emulator,
        case,
        "CreateAutoScalingGroup",
        &[
            ("AutoScalingGroupName", created_group),
            ("MinSize", "0"),
            ("MaxSize", "1"),
            ("DesiredCapacity", "1"),
            ("LaunchTemplate.LaunchTemplateName", template),
            ("VPCZoneIdentifier", &subnet),
        ],
    );
    let created_instances = awaited_instances_in(&emulator, case, created_group, IN_SERVICE, 1);
    assert_eq!(
        created_instances.len(),
        1,
        "case {case:?}: a group created wanting one instance must report it {IN_SERVICE}, got \
         {created_instances:?}; the log:\n{}",
        emulator.log()
    );
}

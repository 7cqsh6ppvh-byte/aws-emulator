// SPDX-License-Identifier: CC0-1.0

//! The ASG-launch EventBridge pattern differential, walked exactly the way a client walks it:
//! a rule whose pattern cannot match the launch receives nothing, the SAME rule corrected
//! receives the NEXT launch — and the next launch is the one the group makes after it has been
//! taken back to zero capacity and the queue drained.
//!
//! RULE: an Auto Scaling group publishes one `aws.autoscaling` /
//! `EC2 Instance Launch Successful` envelope per instance it brings into service, onto the
//! default event bus OF THE REGION THE GROUP LIVES IN, and EventBridge delivers each envelope to
//! the targets of every rule whose CURRENT `EventPattern` agrees with it — so a capacity walk
//! 0 -> 1 -> 0 -> 1 is observable, step by step, on the group itself and on the queue of
//! whichever rule matches at the time of each step.
//!
//! [`crate::autoscaling_lifecycle_events_reach_a_corrected_rule`] pins the correction on ONE
//! scale-out with an unconditioned queue policy. What only this suite reaches is the walk back
//! to zero in between — the group has to report the termination and EMPTY its `Instances` before
//! the next scale-out is asked for — the queue policy a client actually writes, which grants
//! `events.amazonaws.com` the send only for the ARN of the rule making it (`aws:SourceArn`), and
//! the REGION the whole walk is made in: the rows differ along that Region, because nothing of
//! the chain is the default Region's — the group, the bus, the rule, the queue and the
//! publication are all of the Region the client addressed.

use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::autoscaling_notification_reaches_its_subscribed_queue::{autoscaling, ec2, sqs};
use crate::cloudwatch_alarm_action_reaches_its_subscribed_queue::{authorization, router};
use crate::query_wire::{element, elements};

/// The `source` and the two `detail-type`s Auto Scaling publishes an instance lifecycle step
/// under, spelled out here rather than imported, so a wrong constant in the implementation
/// cannot make this suite pass.
const EVENT_SOURCE: &str = "aws.autoscaling";
const LAUNCH_SUCCESSFUL: &str = "EC2 Instance Launch Successful";
const TERMINATE_SUCCESSFUL: &str = "EC2 Instance Terminate Successful";

/// The published Systems Manager alias a client reads the current Amazon Linux image id from,
/// which is what the launch template below names — the way a client that cannot hardcode a
/// per-Region AMI id discovers one.
const IMAGE_ALIAS: &str = "/aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64";

/// How long a leg waits for a clock-owed move — a launch, a termination, or the publication
/// that reports one — and how often it looks. Every wait is on the CONDITION, so a loaded
/// machine spends longer rather than failing.
const DEADLINE: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(100);

/// The long poll a read of the target queue makes, the way a consumer waiting for a delivery
/// reads one: "if no messages are available and the wait time expires, the call returns
/// successfully with an empty list" (`ReceiveMessageRequest$WaitTimeSeconds`).
const LONG_POLL_SECONDS: u32 = 1;

/// How many times the leg re-reads a queue that must stay EMPTY: the absence is asserted over a
/// run of reads rather than one, so a delivery that arrives late still fails the leg.
const HELD_READS: usize = 5;

/// One walk of the rule under repair, in one Region.
struct Walk {
    /// What a failing assertion names this row by.
    case: &'static str,
    /// The Region every call of the row is addressed and signed for.
    region: &'static str,
    /// The Availability Zone of that Region the group places its instance in.
    zone: &'static str,
    /// The network the group is placed in, and the subnet inside it.
    vpc_cidr: &'static str,
    subnet_cidr: &'static str,
    /// The group, its launch template, the rule under repair and the rule's target queue.
    group: &'static str,
    template: &'static str,
    rule: &'static str,
    queue: &'static str,
}

/// One EventBridge call (`awsJson1_1`, `AWSEvents.<Operation>`) that must answer 200.
async fn events(
    router: &MultiServiceRouter,
    walk: &Walk,
    operation: &str,
    body: &Value,
) -> Value {
    let region = walk.region;
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("events.{region}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("AWSEvents.{operation}"))
        .header("authorization", authorization("events", region))
        .body(Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    assert_eq!(
        status, 200,
        "case {:?}: expected HTTP 200 from EventBridge {operation}, got {status} with {parsed}",
        walk.case
    );
    parsed
}

/// The image id the published alias resolves to in this row's Region, read through Systems
/// Manager's own wire.
async fn published_image_id(router: &MultiServiceRouter, walk: &Walk) -> String {
    let region = walk.region;
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("ssm.{region}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", "AmazonSSM.GetParameter")
        .header("authorization", authorization("ssm", region))
        .body(Bytes::from(json!({"Name": IMAGE_ALIAS}).to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let answered: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    assert_eq!(
        response.status().as_u16(),
        200,
        "case {:?}: GetParameter({IMAGE_ALIAS}) must answer 200, got {answered}",
        walk.case
    );
    answered["Parameter"]["Value"]
        .as_str()
        .unwrap_or_else(|| panic!("case {:?}: no published image id in {answered}", walk.case))
        .to_string()
}

/// The pattern a rule carries to match ONE detail type of ONE group, which is the pattern a
/// client watching a single group writes.
fn group_pattern(walk: &Walk, detail_type: &str) -> String {
    json!({
        "source": [EVENT_SOURCE],
        "detail-type": [detail_type],
        "detail": { "AutoScalingGroupName": [walk.group] },
    })
    .to_string()
}

/// Put (or re-put) this row's rule with `pattern`, answering its ARN.
async fn put_rule(router: &MultiServiceRouter, walk: &Walk, pattern: &str) -> String {
    let answer = events(
        router,
        walk,
        "PutRule",
        &json!({ "Name": walk.rule, "EventPattern": pattern, "State": "ENABLED" }),
    )
    .await;
    answer["RuleArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {:?}: no RuleArn in {answer}", walk.case))
        .to_string()
}

/// A queue whose policy grants `events.amazonaws.com` the `sqs:SendMessage` a target needs, and
/// grants it only for the deliveries of the rule `rule_arn` names.
async fn given_queue(router: &MultiServiceRouter, walk: &Walk, rule_arn: &str) -> (String, String) {
    let (case, region) = (walk.case, walk.region);
    let created = sqs(
        router,
        case,
        region,
        "CreateQueue",
        &json!({ "QueueName": walk.queue }),
    )
    .await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueUrl in {created}"))
        .to_string();
    let attributes = sqs(
        router,
        case,
        region,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": ["QueueArn"] }),
    )
    .await;
    let queue_arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueArn in {attributes}"))
        .to_string();
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "events.amazonaws.com" },
            "Action": "sqs:SendMessage",
            "Resource": queue_arn,
            "Condition": { "ArnEquals": { "aws:SourceArn": rule_arn } },
        }],
    })
    .to_string();
    sqs(
        router,
        case,
        region,
        "SetQueueAttributes",
        &json!({ "QueueUrl": url, "Attributes": { "Policy": policy } }),
    )
    .await;
    (url, queue_arn)
}

/// Every envelope waiting on the queue at `url` right now, deleting what it hands over so a
/// later leg reads only what arrived since.
async fn drain(router: &MultiServiceRouter, walk: &Walk, url: &str) -> Vec<Value> {
    let (case, region) = (walk.case, walk.region);
    let received = sqs(
        router,
        case,
        region,
        "ReceiveMessage",
        &json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": 10,
            "WaitTimeSeconds": LONG_POLL_SECONDS,
        }),
    )
    .await;
    let messages = received["Messages"].as_array().cloned().unwrap_or_default();
    let mut envelopes = Vec::with_capacity(messages.len());
    for message in &messages {
        let body = message["Body"].as_str().unwrap_or_default();
        envelopes.push(serde_json::from_str::<Value>(body).unwrap_or(Value::Null));
        if let Some(handle) = message["ReceiptHandle"].as_str() {
            sqs(
                router,
                case,
                region,
                "DeleteMessage",
                &json!({ "QueueUrl": url, "ReceiptHandle": handle }),
            )
            .await;
        }
    }
    envelopes
}

/// Poll the queue at `url` until an envelope of `detail_type` has been delivered, and answer it.
async fn envelope_of(
    router: &MultiServiceRouter,
    walk: &Walk,
    url: &str,
    detail_type: &str,
) -> Value {
    let case = walk.case;
    let deadline = Instant::now() + DEADLINE;
    let mut seen: Vec<Value> = Vec::new();
    loop {
        seen.extend(drain(router, walk, url).await);
        if let Some(found) = seen
            .iter()
            .find(|envelope| envelope["detail-type"].as_str() == Some(detail_type))
        {
            return found.clone();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected an envelope of {detail_type} on the queue, got {seen:?}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// The instance ids this row's group reports right now.
async fn group_instances(router: &MultiServiceRouter, walk: &Walk) -> Vec<String> {
    let body = autoscaling(
        router,
        walk.case,
        walk.region,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", walk.group)],
    )
    .await;
    elements(&body, "InstanceId")
}

/// Set the group's desired capacity, the way the recorded client sets it.
async fn set_desired_capacity(router: &MultiServiceRouter, walk: &Walk, capacity: &str) {
    autoscaling(
        router,
        walk.case,
        walk.region,
        "SetDesiredCapacity",
        &[
            ("AutoScalingGroupName", walk.group),
            ("DesiredCapacity", capacity),
            ("HonorCooldown", "false"),
        ],
    )
    .await;
}

/// Poll the group until it reports exactly `wanted` instances, and answer them.
async fn instances_settle_to(
    router: &MultiServiceRouter,
    walk: &Walk,
    wanted: usize,
) -> Vec<String> {
    let case = walk.case;
    let deadline = Instant::now() + DEADLINE;
    loop {
        let held = group_instances(router, walk).await;
        if held.len() == wanted {
            return held;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the group to hold {wanted} instance(s), got {held:?}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// Stand up this row's network, launch source, rule, queue and group, and answer the queue's
/// url.
async fn given_walk(router: &MultiServiceRouter, walk: &Walk) -> String {
    let (case, region) = (walk.case, walk.region);
    let image = published_image_id(router, walk).await;
    let vpc = element(
        &ec2(
            router,
            case,
            region,
            "CreateVpc",
            &[("CidrBlock", walk.vpc_cidr)],
        )
        .await,
        "vpcId",
    );
    let subnet = element(
        &ec2(
            router,
            case,
            region,
            "CreateSubnet",
            &[
                ("VpcId", &vpc),
                ("CidrBlock", walk.subnet_cidr),
                ("AvailabilityZone", walk.zone),
            ],
        )
        .await,
        "subnetId",
    );
    ec2(
        router,
        case,
        region,
        "CreateLaunchTemplate",
        &[
            ("LaunchTemplateName", walk.template),
            ("LaunchTemplateData.ImageId", &image),
            ("LaunchTemplateData.InstanceType", "t3.micro"),
        ],
    )
    .await;

    // The rule starts out pinned to the TERMINATE detail-type, so a launch cannot reach it, and
    // the queue grants the send only for this rule's own ARN.
    let rule_arn = put_rule(router, walk, &group_pattern(walk, TERMINATE_SUCCESSFUL)).await;
    let (queue_url, queue_arn) = given_queue(router, walk, &rule_arn).await;
    let targets = events(
        router,
        walk,
        "PutTargets",
        &json!({ "Rule": walk.rule, "Targets": [{ "Id": "sqs-target", "Arn": queue_arn }] }),
    )
    .await;
    assert_eq!(
        targets["FailedEntryCount"],
        json!(0),
        "case {case:?}: PutTargets reported a failed entry: {targets}"
    );

    autoscaling(
        router,
        case,
        region,
        "CreateAutoScalingGroup",
        &[
            ("AutoScalingGroupName", walk.group),
            ("MinSize", "0"),
            ("MaxSize", "2"),
            ("DesiredCapacity", "0"),
            ("LaunchTemplate.LaunchTemplateName", walk.template),
            ("VPCZoneIdentifier", &subnet),
        ],
    )
    .await;
    queue_url
}

/// RULE: the rule's CURRENT pattern decides every delivery — a launch reaches no rule pinned to
/// the terminate detail-type, and the same rule corrected to the launch detail-type receives the
/// group's next launch — whatever Region the group, the bus, the rule and the queue live in.
#[tokio::test]
async fn a_corrected_rule_receives_the_launch_of_the_next_capacity_cycle() {
    let router = router();
    // The rows differ in the Region the whole chain is addressed in: the default Region of this
    // emulator, and another one, where every ARN, the default bus the publication reaches and the
    // image the alias resolves to are that Region's.
    for walk in [
        Walk {
            case: "the walk in the emulator's default Region",
            region: "us-east-1",
            zone: "us-east-1a",
            vpc_cidr: "10.81.0.0/16",
            subnet_cidr: "10.81.1.0/24",
            group: "asgcycle-east-group",
            template: "asgcycle-east-template",
            rule: "asgcycle-east-rule",
            queue: "asgcycle-east-queue",
        },
        Walk {
            case: "the same walk in another Region",
            region: "us-west-2",
            zone: "us-west-2a",
            vpc_cidr: "10.82.0.0/16",
            subnet_cidr: "10.82.1.0/24",
            group: "asgcycle-west-group",
            template: "asgcycle-west-template",
            rule: "asgcycle-west-rule",
            queue: "asgcycle-west-queue",
        },
    ] {
        let case = walk.case;
        let queue_url = given_walk(&router, &walk).await;

        // 0 -> 1: the group reports the instance it launched...
        set_desired_capacity(&router, &walk, "1").await;
        let first = instances_settle_to(&router, &walk, 1).await;
        // ...and the rule that cannot match receives nothing from that launch, over a run of
        // reads.
        for read in 0..HELD_READS {
            let quiet = drain(&router, &walk, &queue_url).await;
            assert!(
                quiet.is_empty(),
                "case {case:?}, read {read}: a rule pinned to {TERMINATE_SUCCESSFUL} receives \
                 nothing from a launch, got {quiet:?}"
            );
        }

        // The SAME rule, corrected to the launch detail-type, then the walk back to zero: the
        // termination is not what this rule matches either, so the queue is drained and the next
        // scale-out is what must arrive.
        put_rule(&router, &walk, &group_pattern(&walk, LAUNCH_SUCCESSFUL)).await;
        set_desired_capacity(&router, &walk, "0").await;
        let emptied = instances_settle_to(&router, &walk, 0).await;
        assert!(
            emptied.is_empty(),
            "case {case:?}: the group must report no instance at zero capacity, got {emptied:?}"
        );
        drain(&router, &walk, &queue_url).await;

        // 0 -> 1 again: the corrected rule's target receives THIS launch.
        set_desired_capacity(&router, &walk, "1").await;
        let delivered = envelope_of(&router, &walk, &queue_url, LAUNCH_SUCCESSFUL).await;
        let second = instances_settle_to(&router, &walk, 1).await;
        assert_eq!(
            (
                delivered["source"].as_str(),
                delivered["detail-type"].as_str(),
                delivered["region"].as_str(),
                delivered["detail"]["AutoScalingGroupName"].as_str(),
            ),
            (
                Some(EVENT_SOURCE),
                Some(LAUNCH_SUCCESSFUL),
                Some(walk.region),
                Some(walk.group),
            ),
            "case {case:?}: expected the group's own launch envelope, got {delivered}"
        );
        let launched = delivered["detail"]["EC2InstanceId"]
            .as_str()
            .unwrap_or_default();
        assert!(
            second.iter().any(|held| held == launched)
                && !first.iter().any(|held| held == launched),
            "case {case:?}: the envelope must name the instance of THIS cycle, got {launched} \
             with {second:?} after {first:?}"
        );
    }
}

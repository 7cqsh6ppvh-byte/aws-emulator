// SPDX-License-Identifier: CC0-1.0

//! A group placed in a subnet the client DISCOVERED — rather than one it created — launches and
//! has its launch announced, over the production service set.
//!
//! RULE: an Auto Scaling group launches into the subnet its `VPCZoneIdentifier` names and
//! publishes one `aws.autoscaling` / `EC2 Instance Launch Successful` envelope for the instance
//! it brings into service, whichever of the account's subnets that is and whichever Availability
//! Zone holds it — so a client that reads the account's own network out of Amazon EC2
//! (`DescribeVpcs`, `DescribeSubnets`, `DescribeInstanceTypeOfferings`) instead of creating one
//! gets the same launch and the same delivery to the target of the rule that matches it.
//!
//! The suites beside this one place their groups in a VPC and subnet they CREATE
//! ([`crate::asg_launch_rule_correction_over_a_zero_capacity_cycle`],
//! [`crate::autoscaling_lifecycle_events_reach_a_corrected_rule`]). What only this suite reaches
//! is the ambient network an account already has: the rows differ along WHICH of the discovered
//! subnets the group is placed in, because the zone that holds it is what the rule generalises
//! over.

use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::autoscaling_notification_reaches_its_subscribed_queue::{autoscaling, ec2, sqs};
use crate::cloudwatch_alarm_action_reaches_its_subscribed_queue::{authorization, router};
use crate::query_wire::{element, elements, items_of};

/// The `source` and the `detail-type` Auto Scaling publishes a completed launch under, spelled
/// out here rather than imported, so a wrong constant in the implementation cannot make a row
/// pass.
const EVENT_SOURCE: &str = "aws.autoscaling";
const LAUNCH_SUCCESSFUL: &str = "EC2 Instance Launch Successful";

/// The published Systems Manager alias a client reads the current Amazon Linux image id from,
/// which is what the launch template below names.
const IMAGE_ALIAS: &str = "/aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64";

/// The instance type every launch template here names, and the type a usable subnet's zone has
/// to offer.
const INSTANCE_TYPE: &str = "t3.micro";

/// The Region the whole chain is addressed in.
const REGION: &str = "us-east-1";

/// How long a leg waits for a clock-owed move or the publication that reports one, and how often
/// it looks. Every wait is on the CONDITION, so a loaded machine spends longer rather than
/// failing.
const DEADLINE: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(100);

/// The long poll a read of the target queue makes, the way a consumer waiting for a delivery
/// reads one.
const LONG_POLL_SECONDS: u32 = 1;

/// WHICH of the account's own usable subnets the row places its group in.
#[derive(Debug, Clone, Copy)]
enum Placement {
    /// The first subnet the account answers with, in the first zone that offers the type.
    First,
    /// The last of them, which is a different Availability Zone wherever the Region has more
    /// than one.
    Last,
}

/// One row: where the group is placed, and the names its resources take.
struct Row {
    case: &'static str,
    placement: Placement,
    group: &'static str,
    template: &'static str,
    rule: &'static str,
    queue: &'static str,
}

/// One EventBridge call (`awsJson1_1`, `AWSEvents.<Operation>`) that must answer 200.
async fn events(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("events.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("AWSEvents.{operation}"))
        .header("authorization", authorization("events", REGION))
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
        "case {case:?}: expected HTTP 200 from EventBridge {operation}, got {status} with {parsed}"
    );
    parsed
}

/// The image id the published alias resolves to, read through Systems Manager's own wire.
async fn published_image_id(router: &MultiServiceRouter, case: &str) -> String {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("ssm.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", "AmazonSSM.GetParameter")
        .header("authorization", authorization("ssm", REGION))
        .body(Bytes::from(json!({"Name": IMAGE_ALIAS}).to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let answered: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    assert_eq!(
        response.status().as_u16(),
        200,
        "case {case:?}: GetParameter({IMAGE_ALIAS}) must answer 200, got {answered}"
    );
    answered["Parameter"]["Value"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no published image id in {answered}"))
        .to_string()
}

/// The subnets a client that created no network finds for itself: the subnets of the VPC the
/// account already holds, in the zones its Amazon EC2 offers [`INSTANCE_TYPE`] in, in the order
/// the account answers with.
async fn usable_subnets(router: &MultiServiceRouter, case: &str) -> Vec<String> {
    let vpcs = ec2(router, case, REGION, "DescribeVpcs", &[]).await;
    let vpc = element(&vpcs, "vpcId");
    let offerings = ec2(
        router,
        case,
        REGION,
        "DescribeInstanceTypeOfferings",
        &[
            ("LocationType", "availability-zone"),
            ("Filter.1.Name", "instance-type"),
            ("Filter.1.Value.1", INSTANCE_TYPE),
        ],
    )
    .await;
    let zones = elements(&offerings, "location");
    assert!(
        !zones.is_empty(),
        "case {case:?}: some zone of {REGION} must offer {INSTANCE_TYPE}, got {offerings}"
    );
    let subnets = ec2(
        router,
        case,
        REGION,
        "DescribeSubnets",
        &[("Filter.1.Name", "vpc-id"), ("Filter.1.Value.1", &vpc)],
    )
    .await;
    let usable: Vec<String> = items_of(&subnets)
        .into_iter()
        .filter_map(|item| {
            let id = elements(item, "subnetId").into_iter().next()?;
            let zone = elements(item, "availabilityZone").into_iter().next()?;
            zones.contains(&zone).then_some(id)
        })
        .collect();
    assert!(
        !usable.is_empty(),
        "case {case:?}: the account's own network must hold a subnet in a zone offering \
         {INSTANCE_TYPE}, got {subnets}"
    );
    usable
}

/// Every envelope waiting on the queue at `url` right now, deleting what it hands over so a
/// later read sees only what arrived since.
async fn drain(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<Value> {
    let received = sqs(
        router,
        case,
        REGION,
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
                REGION,
                "DeleteMessage",
                &json!({ "QueueUrl": url, "ReceiptHandle": handle }),
            )
            .await;
        }
    }
    envelopes
}

/// The rule `name` matching this group's launches, pointed at a queue of its own whose grant to
/// EventBridge is scoped to that rule; answers the queue's url.
async fn given_rule_with_queue(router: &MultiServiceRouter, row: &Row) -> String {
    let case = row.case;
    let pattern = json!({
        "source": [EVENT_SOURCE],
        "detail-type": [LAUNCH_SUCCESSFUL],
        "detail": { "AutoScalingGroupName": [row.group] },
    })
    .to_string();
    let put = events(
        router,
        case,
        "PutRule",
        &json!({ "Name": row.rule, "EventPattern": pattern, "State": "ENABLED" }),
    )
    .await;
    let rule_arn = put["RuleArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no RuleArn in {put}"))
        .to_string();
    let created = sqs(
        router,
        case,
        REGION,
        "CreateQueue",
        &json!({ "QueueName": row.queue }),
    )
    .await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueUrl in {created}"))
        .to_string();
    let attributes = sqs(
        router,
        case,
        REGION,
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
        REGION,
        "SetQueueAttributes",
        &json!({ "QueueUrl": url, "Attributes": { "Policy": policy } }),
    )
    .await;
    let targets = events(
        router,
        case,
        "PutTargets",
        &json!({ "Rule": row.rule, "Targets": [{ "Id": "1", "Arn": queue_arn }] }),
    )
    .await;
    assert_eq!(
        targets["FailedEntryCount"],
        json!(0),
        "case {case:?}: PutTargets reported a failed entry: {targets}"
    );
    url
}

/// RULE: a group placed in a subnet the client discovered launches an instance and publishes
/// that launch to the target of the rule matching it, whichever of the account's own subnets it
/// was placed in.
#[tokio::test]
async fn a_group_in_a_discovered_subnet_publishes_the_launch_it_made() {
    let router = router();
    for row in [
        Row {
            case: "the group in the first subnet the account answers with",
            placement: Placement::First,
            group: "discovered-first-group",
            template: "discovered-first-template",
            rule: "discovered-first-rule",
            queue: "discovered-first-queue",
        },
        Row {
            case: "the group in the last of them",
            placement: Placement::Last,
            group: "discovered-last-group",
            template: "discovered-last-template",
            rule: "discovered-last-rule",
            queue: "discovered-last-queue",
        },
    ] {
        let case = row.case;
        let discovered = usable_subnets(&router, case).await;
        let subnet = match row.placement {
            Placement::First => discovered.first(),
            Placement::Last => discovered.last(),
        }
        .expect("the account holds a usable subnet")
        .clone();
        let image = published_image_id(&router, case).await;
        ec2(
            &router,
            case,
            REGION,
            "CreateLaunchTemplate",
            &[
                ("LaunchTemplateName", row.template),
                ("LaunchTemplateData.ImageId", &image),
                ("LaunchTemplateData.InstanceType", INSTANCE_TYPE),
            ],
        )
        .await;
        let url = given_rule_with_queue(&router, &row).await;
        autoscaling(
            &router,
            case,
            REGION,
            "CreateAutoScalingGroup",
            &[
                ("AutoScalingGroupName", row.group),
                ("MinSize", "0"),
                ("MaxSize", "2"),
                ("DesiredCapacity", "0"),
                ("LaunchTemplate.LaunchTemplateName", row.template),
                ("VPCZoneIdentifier", &subnet),
            ],
        )
        .await;
        autoscaling(
            &router,
            case,
            REGION,
            "SetDesiredCapacity",
            &[
                ("AutoScalingGroupName", row.group),
                ("DesiredCapacity", "1"),
                ("HonorCooldown", "false"),
            ],
        )
        .await;

        // The group reports the instance it launched into the discovered subnet...
        let deadline = Instant::now() + DEADLINE;
        let held = loop {
            let body = autoscaling(
                &router,
                case,
                REGION,
                "DescribeAutoScalingGroups",
                &[("AutoScalingGroupNames.member.1", row.group)],
            )
            .await;
            let held = elements(&body, "InstanceId");
            if !held.is_empty() {
                break held;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the group in {subnet} to hold an instance inside \
                 {DEADLINE:?}, got {body}"
            );
            tokio::time::sleep(POLL).await;
        };

        // ...and that launch is announced to the target of the rule matching it.
        let deadline = Instant::now() + DEADLINE;
        let mut seen: Vec<Value> = Vec::new();
        let delivered = loop {
            seen.extend(drain(&router, case, &url).await);
            if let Some(found) = seen
                .iter()
                .find(|envelope| envelope["detail-type"].as_str() == Some(LAUNCH_SUCCESSFUL))
            {
                break found.clone();
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected a {LAUNCH_SUCCESSFUL} envelope on the queue inside \
                 {DEADLINE:?}, got {seen:?}"
            );
            tokio::time::sleep(POLL).await;
        };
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
                Some(REGION),
                Some(row.group),
            ),
            "case {case:?}: expected the group's own launch envelope, got {delivered}"
        );
        let named = delivered["detail"]["EC2InstanceId"].as_str().unwrap_or("");
        assert!(
            held.iter().any(|instance| instance == named),
            "case {case:?}: the envelope must name an instance the group reports, got {named} \
             beside {held:?}"
        );
    }
}

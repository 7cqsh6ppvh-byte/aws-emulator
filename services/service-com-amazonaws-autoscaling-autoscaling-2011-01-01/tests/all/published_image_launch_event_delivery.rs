// SPDX-License-Identifier: CC0-1.0

//! A group launching from the image a client resolves out of Systems Manager publishes its
//! instance lifecycle events, and a consumer WAITING on the target queue is handed them.
//!
//! The RULE under test: whichever image a group's launch source names, a capacity change that
//! brings an instance into service publishes `EC2 Instance Launch Successful` onto the account's
//! default event bus under `source` `aws.autoscaling`, naming the group in the event's `detail`,
//! and EventBridge delivers that ONE envelope to the targets of every rule whose `EventPattern`
//! agrees with it — and to no rule that names a different `detail-type`. The pattern a rule is
//! judged by is the one it carries NOW, so correcting a rule that could not match delivers the
//! group's NEXT launch to the target it already had.
//!
//! What this suite adds to the launch/terminate table beside it
//! ([`crate::instance_lifecycle_events`], which spans WHICH door moved the capacity and how many
//! instances it moved) is the two things a client of the recorded scenario does and that table
//! does not: the group's launch source names the published Amazon Linux build found through its
//! public Systems Manager parameter — a registered AMI of the account, whose architecture Amazon
//! EC2 weighs the instance type against, rather than an id the catalog does not hold — and the
//! queue's grant to EventBridge is scoped by `aws:SourceArn` to the rule ARN the client builds
//! BEFORE the rule exists. The rows then differ in the SHAPE of the consumer's read: one asks
//! what is on the queue, the other is already holding a waiting read open at the instant the
//! launch is published.
//!
//! The negative half is judged against a CONTROL rule that DOES match the same publication: the
//! mismatched rule's queue is asserted empty only once the control's envelope has arrived, so an
//! emulator that published nothing at all could not satisfy it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_autoscaling_autoscaling_2011_01_01 as autoscaling;
use service_com_amazonaws_ec2_amazonec2 as ec2_service;

use crate::support::{ec2_query, p, query, tag_value, tag_values, REGION};

/// The `source` and the two `detail-type`s Auto Scaling publishes an instance lifecycle step
/// under, spelled out here rather than imported, so a wrong constant in the implementation
/// cannot make a row pass.
const EVENT_SOURCE: &str = "aws.autoscaling";
const LAUNCH_SUCCESSFUL: &str = "EC2 Instance Launch Successful";
const TERMINATE_SUCCESSFUL: &str = "EC2 Instance Terminate Successful";

/// The service principal EventBridge delivers to an Amazon SQS target as, which is what the
/// queue's own resource policy admits.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";

/// The public Systems Manager parameter a client reads the current Amazon Linux 2023 build of
/// this architecture from.
///
/// SOURCE: the published `/aws/service/ami-amazon-linux-latest/` alias namespace, which Systems
/// Manager serves in every Region.
const AL2023_PARAMETER: &str =
    "/aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64";

/// The instance type every launch template below names: one whose architecture is the one the
/// published build above is built for.
const INSTANCE_TYPE: &str = "t3.micro";

/// The block the VPC each row creates is addressed out of, and its subnet's.
const VPC_CIDR: &str = "10.88.0.0/16";
const SUBNET_CIDR: &str = "10.88.1.0/24";

/// How long a row waits for a condition the clock owes, and how often it looks. Generous on
/// purpose: every wait below is on the CONDITION, so machine load decides when a row finishes
/// and never whether it passes.
const DEADLINE: Duration = Duration::from_secs(60);
const LOOK_INTERVAL: Duration = Duration::from_millis(25);

/// How many times a row re-reads the queue that must stay EMPTY, after the control rule's target
/// has already been handed the same publication.
const HELD_READS: usize = 10;

/// How long one WAITING read asks Amazon SQS to hold the call open for, which is how the
/// recorded client waits for a delivery rather than spinning on empty reads.
const LONG_POLL_SECONDS: u64 = 5;

/// One emulator: Auto Scaling, Amazon EC2, Systems Manager, EventBridge and Amazon SQS over ONE
/// shared engine — every service a published lifecycle event travels through, plus the one a
/// client resolves its AMI from.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(autoscaling::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(ec2_service::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(service_com_amazonaws_ssm_amazonssm::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_eventbridge_awsevents::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        engine,
    ));
    router
}

/// One `awsJson` RPC call that must be served, as the JSON it answered.
async fn rpc(
    router: &MultiServiceRouter,
    case: &str,
    signing_name: &str,
    target_prefix: &str,
    json_version: &str,
    operation: &str,
    body: Value,
) -> Value {
    let (status, answered) = crate::support::json_rpc(
        router,
        signing_name,
        target_prefix,
        json_version,
        operation,
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: {operation} must be served, got {status} with {answered}"
    );
    answered
}

/// One EventBridge call that must be served.
async fn events(router: &MultiServiceRouter, case: &str, operation: &str, body: Value) -> Value {
    rpc(router, case, "events", "AWSEvents", "1.1", operation, body).await
}

/// One Amazon SQS call that must be served.
async fn sqs(router: &MultiServiceRouter, case: &str, operation: &str, body: Value) -> Value {
    rpc(router, case, "sqs", "AmazonSQS", "1.0", operation, body).await
}

/// One Amazon EC2 call that must be served.
async fn ec2(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    params: &[(String, String)],
) -> String {
    let (status, body) = ec2_query(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: EC2 {action} must be served, got {status} with {body}"
    );
    body
}

/// One Auto Scaling call that must be served.
async fn asg(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    let (status, body) = query(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: Auto Scaling {action} must be served, got {status} with {body}"
    );
    body
}

/// The image id the public Systems Manager parameter `name` resolves to.
async fn image_from_parameter(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let answered = rpc(
        router,
        case,
        "ssm",
        "AmazonSSM",
        "1.1",
        "GetParameter",
        json!({ "Name": name }),
    )
    .await;
    answered["Parameter"]["Value"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a value for {name}, got {answered}"))
        .to_string()
}

/// The VPC and subnet a row places its group in, created through Amazon EC2's own wire.
async fn given_network(router: &MultiServiceRouter, case: &str) -> String {
    let vpc = ec2(router, case, "CreateVpc", &[p("CidrBlock", VPC_CIDR)]).await;
    let vpc_id = tag_value(&vpc, "vpcId");
    assert!(
        !vpc_id.is_empty(),
        "case {case:?}: CreateVpc must report the vpc's id, got {vpc}"
    );
    let zone = ec2_service::state::availability_zones_in_region(REGION)
        .first()
        .map(|zone| zone.zone_name.clone())
        .unwrap_or_else(|| panic!("case {case:?}: {REGION} must have an Availability Zone"));
    let subnet = ec2(
        router,
        case,
        "CreateSubnet",
        &[
            p("VpcId", vpc_id),
            p("CidrBlock", SUBNET_CIDR),
            p("AvailabilityZone", zone),
        ],
    )
    .await;
    let subnet_id = tag_value(&subnet, "subnetId");
    assert!(
        !subnet_id.is_empty(),
        "case {case:?}: CreateSubnet must report the subnet's id, got {subnet}"
    );
    subnet_id
}

/// The pattern a client watching ONE group writes for one of this service's detail types.
fn group_pattern(detail_type: &str, group: &str) -> Value {
    json!({
        "source": [EVENT_SOURCE],
        "detail-type": [detail_type],
        "detail": { "AutoScalingGroupName": [group] },
    })
}

/// Put (or re-put) the ENABLED rule `name` with `pattern`, leaving its targets alone; answers the
/// ARN the rule reports for itself.
async fn put_rule(router: &MultiServiceRouter, case: &str, name: &str, pattern: &Value) -> String {
    let put = events(
        router,
        case,
        "PutRule",
        json!({ "Name": name, "EventPattern": pattern.to_string(), "State": "ENABLED" }),
    )
    .await;
    put["RuleArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: PutRule must report the rule's ARN, got {put}"))
        .to_string()
}

/// The ARN a rule of the account's default bus carries, as a client builds it for a queue's grant
/// BEFORE the rule exists.
fn expected_rule_arn(name: &str) -> String {
    format!(
        "arn:aws:events:{REGION}:{}:rule/{name}",
        ::engine::emulator_account_id()
    )
}

/// The queue `name`, admitting EventBridge's send on behalf of the rule `rule_arn` and nothing
/// else; answers its url and the ARN a rule names it by.
async fn given_queue(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    rule_arn: &str,
) -> (String, String) {
    let created = sqs(router, case, "CreateQueue", json!({ "QueueName": name })).await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueUrl in {created}"))
        .to_string();
    let attributes = sqs(
        router,
        case,
        "GetQueueAttributes",
        json!({ "QueueUrl": &url, "AttributeNames": ["QueueArn"] }),
    )
    .await;
    let queue_arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueArn in {attributes}"))
        .to_string();
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": EVENTS_PRINCIPAL },
            "Action": "sqs:SendMessage",
            "Resource": &queue_arn,
            "Condition": { "ArnEquals": { "aws:SourceArn": rule_arn } },
        }],
    });
    sqs(
        router,
        case,
        "SetQueueAttributes",
        json!({ "QueueUrl": &url, "Attributes": { "Policy": document.to_string() } }),
    )
    .await;
    (url, queue_arn)
}

/// The ENABLED rule `name` matching `pattern`, pointed at a queue of its own whose grant to
/// EventBridge is scoped to that rule; answers the queue's url.
async fn given_rule_with_queue(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    pattern: &Value,
) -> String {
    let built = expected_rule_arn(name);
    let (url, queue_arn) = given_queue(router, case, name, &built).await;
    let reported = put_rule(router, case, name, pattern).await;
    assert_eq!(
        reported, built,
        "case {case:?}: a rule of the default bus reports the ARN a client builds for it"
    );
    let targeted = events(
        router,
        case,
        "PutTargets",
        json!({ "Rule": name, "Targets": [{ "Id": "1", "Arn": &queue_arn }] }),
    )
    .await;
    assert_eq!(
        targeted["FailedEntryCount"],
        json!(0),
        "case {case:?}: the queue target must be accepted, got {targeted}"
    );
    url
}

/// Every envelope waiting on the queue at `url`, read the way a consumer reads one: waiting
/// `wait_seconds` for one to arrive — zero for a read that asks what is there RIGHT NOW
/// ("the duration for which the call waits for a message to arrive in the queue before
/// returning", `ReceiveMessageRequest$WaitTimeSeconds`) — and DELETING what it hands over, so a
/// later read sees only what arrived since.
async fn read(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    wait_seconds: u64,
) -> Vec<Value> {
    let received = sqs(
        router,
        case,
        "ReceiveMessage",
        json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": 10,
            "WaitTimeSeconds": wait_seconds,
        }),
    )
    .await;
    let messages = received["Messages"].as_array().cloned().unwrap_or_default();
    let mut taken = Vec::with_capacity(messages.len());
    for message in &messages {
        let raw = message["Body"].as_str().unwrap_or_default();
        taken.push(serde_json::from_str::<Value>(raw).unwrap_or(Value::Null));
        if let Some(handle) = message["ReceiptHandle"].as_str() {
            sqs(
                router,
                case,
                "DeleteMessage",
                json!({ "QueueUrl": url, "ReceiptHandle": handle }),
            )
            .await;
        }
    }
    taken
}

/// Collect envelopes off the queue at `url` — and ONLY off that queue — until one of
/// `detail_type` has been delivered, and answer it.
///
/// Nothing in this loop calls Auto Scaling, which is the point: a client that watches a group
/// through EventBridge makes no further call to the service that publishes. `wait_seconds` is how
/// long each read is held open, so a row can have the read already in flight when the
/// publication is made.
async fn envelope_of(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    detail_type: &str,
    wait_seconds: u64,
) -> Value {
    let giving_up_at = Instant::now() + DEADLINE;
    let mut seen: Vec<Value> = Vec::new();
    loop {
        seen.extend(read(router, case, url, wait_seconds).await);
        if let Some(found) = seen
            .iter()
            .find(|envelope| envelope["detail-type"] == json!(detail_type))
        {
            return found.clone();
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: expected an envelope of {detail_type} on the queue inside \
             {DEADLINE:?}, got {seen:?}"
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// The instance ids the group `name` reports right now.
async fn group_instances(router: &MultiServiceRouter, case: &str, name: &str) -> Vec<String> {
    let body = asg(
        router,
        case,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", name)],
    )
    .await;
    tag_values(&body, "InstanceId")
}

/// Ask for `capacity` on the group `group`, the way the recorded client does.
async fn set_desired_capacity(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    capacity: &str,
) {
    asg(
        router,
        case,
        "SetDesiredCapacity",
        &[
            ("AutoScalingGroupName", group),
            ("DesiredCapacity", capacity),
            ("HonorCooldown", "false"),
        ],
    )
    .await;
}

/// Set the group's capacity and wait until it holds `wanted` instances; answers them.
async fn scaled_to(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    capacity: &str,
    wanted: usize,
) -> Vec<String> {
    set_desired_capacity(router, case, group, capacity).await;
    let giving_up_at = Instant::now() + DEADLINE;
    loop {
        let held = group_instances(router, case, group).await;
        if held.len() == wanted {
            return held;
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: expected the group to hold {wanted} instance(s) inside {DEADLINE:?}, \
             got {held:?}"
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// Assert `envelope` reports the launch of an instance of `group`, and answer the instance id it
/// names.
fn assert_launch_envelope(case: &str, envelope: &Value, group: &str) -> String {
    assert_eq!(
        (
            envelope["source"].clone(),
            envelope["detail-type"].clone(),
            envelope["detail"]["AutoScalingGroupName"].clone(),
        ),
        (json!(EVENT_SOURCE), json!(LAUNCH_SUCCESSFUL), json!(group)),
        "case {case:?}: expected the group's own launch envelope, got {envelope}"
    );
    envelope["detail"]["EC2InstanceId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: the envelope must name its instance, got {envelope}")
        })
        .to_string()
}

/// One row: the SHAPE of the consumer's read, and the names its resources take.
struct Row {
    case: &'static str,
    /// Whether the consumer is ALREADY holding a read open, which the service keeps open, at the
    /// instant the launch it waits for is published.
    waiting_reader: bool,
    group: &'static str,
    template: &'static str,
    /// The rule under test, which starts out naming the detail type a launch does NOT publish.
    rule: &'static str,
    /// The control rule, which names the launch detail type throughout: its arrival is what
    /// proves the publication was made at all.
    control: &'static str,
}

/// RULE: a group launching from the published image its public parameter names publishes its
/// launch once, EventBridge hands that envelope to every rule whose current pattern agrees with
/// it and to no rule that names the other detail type, and a rule corrected to the launch detail
/// type receives the group's next launch at the target it already had.
async fn launch_events_reach_the_corrected_rule(row: &Row) {
    let case = row.case;
    let router = emulator();
    let subnet = given_network(&router, case).await;
    let image_id = image_from_parameter(&router, case, AL2023_PARAMETER).await;
    ec2(
        &router,
        case,
        "CreateLaunchTemplate",
        &[
            p("LaunchTemplateName", row.template),
            p("LaunchTemplateData.ImageId", image_id),
            p("LaunchTemplateData.InstanceType", INSTANCE_TYPE),
        ],
    )
    .await;

    // The CONTROL, which matches every launch of this group from the start, and the rule under
    // test, which starts out matching only the terminate detail type.
    let control_url = given_rule_with_queue(
        &router,
        case,
        row.control,
        &group_pattern(LAUNCH_SUCCESSFUL, row.group),
    )
    .await;
    let url = given_rule_with_queue(
        &router,
        case,
        row.rule,
        &group_pattern(TERMINATE_SUCCESSFUL, row.group),
    )
    .await;

    asg(
        &router,
        case,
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

    // The scale-out: the group holds an instance, the control rule's target is handed its launch
    // — which is what says the publication was made — and the rule that cannot match receives
    // nothing from that same publication.
    let held = scaled_to(&router, case, row.group, "1", 1).await;
    let first = held
        .first()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the group must name its instance"));
    let delivered = envelope_of(&router, case, &control_url, LAUNCH_SUCCESSFUL, 0).await;
    assert_eq!(
        assert_launch_envelope(case, &delivered, row.group),
        first,
        "case {case:?}: the control receives the launch of the instance the group reports"
    );
    for look in 0..HELD_READS {
        let quiet = read(&router, case, &url, 0).await;
        assert!(
            quiet.is_empty(),
            "case {case:?}, read {look}: a rule naming only {TERMINATE_SUCCESSFUL} receives \
             nothing from a launch the control was handed, got {quiet:?}"
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }

    // The SAME rule, with its pattern corrected and its target untouched: the walk down to
    // nothing and back up delivers the group's next launch to it.
    put_rule(
        &router,
        case,
        row.rule,
        &group_pattern(LAUNCH_SUCCESSFUL, row.group),
    )
    .await;
    let emptied = scaled_to(&router, case, row.group, "0", 0).await;
    assert!(
        emptied.is_empty(),
        "case {case:?}: the group must hold nothing at capacity zero, got {emptied:?}"
    );
    for drained in [&url, &control_url] {
        let _ = read(&router, case, drained, 0).await;
    }
    let delivered = if row.waiting_reader {
        // The consumer's read is OPEN when the launch is published: the capacity change is made
        // while the service holds that read, so only a delivery made during it can end it.
        let waiting = envelope_of(&router, case, &url, LAUNCH_SUCCESSFUL, LONG_POLL_SECONDS);
        let scaling = set_desired_capacity(&router, case, row.group, "1");
        let (delivered, ()) = tokio::join!(waiting, scaling);
        delivered
    } else {
        let _ = scaled_to(&router, case, row.group, "1", 1).await;
        envelope_of(&router, case, &url, LAUNCH_SUCCESSFUL, 0).await
    };
    let named = assert_launch_envelope(case, &delivered, row.group);
    assert_ne!(
        named, first,
        "case {case:?}: the walk down and back up launches a NEW instance, got the first again"
    );
    let instances = group_instances(&router, case, row.group).await;
    assert!(
        instances.contains(&named),
        "case {case:?}: the envelope must name an instance the group itself reports, got {named} \
         beside {instances:?}"
    );
    // One publication reaches EVERY rule whose pattern agrees with it, so the control was handed
    // that same launch too.
    let control = envelope_of(&router, case, &control_url, LAUNCH_SUCCESSFUL, 0).await;
    assert_eq!(
        assert_launch_envelope(case, &control, row.group),
        named,
        "case {case:?}: the control and the corrected rule are handed the same launch"
    );
}

#[tokio::test]
async fn a_corrected_rule_receives_the_next_launch_of_a_published_image_group() {
    launch_events_reach_the_corrected_rule(&Row {
        case: "a consumer that asks what is on the queue",
        waiting_reader: false,
        group: "ssm-image-events",
        template: "ssm-image-template",
        rule: "ssm-image-rule",
        control: "ssm-image-control",
    })
    .await;
}

#[tokio::test]
async fn a_waiting_readers_corrected_rule_receives_the_launch_published_during_its_read() {
    launch_events_reach_the_corrected_rule(&Row {
        case: "a consumer already holding a waiting read open when the launch is published",
        waiting_reader: true,
        group: "waiting-reader-events",
        template: "waiting-reader-template",
        rule: "waiting-reader-rule",
        control: "waiting-reader-control",
    })
    .await;
}

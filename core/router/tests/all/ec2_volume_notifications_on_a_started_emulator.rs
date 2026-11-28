// SPDX-License-Identifier: CC0-1.0

//! Which calls on an EBS volume publish an `EBS Volume Notification` on the emulator a client
//! STARTS: the built binary, on its own port, with request authentication on, reached over TLS
//! with SigV4-signed calls.
//!
//! The RULE under test: **an `EBS Volume Notification` reports an outcome of the VOLUME's OWN
//! lifecycle — the volume coming into being (`createVolume`) and the volume leaving the account
//! (`deleteVolume`) — published once onto the account's default event bus as `source` `aws.ec2`
//! / `detail-type` `EBS Volume Notification`, naming the volume in `resources` and carrying in
//! the event `detail` the call it is the outcome of, its `result`, the `cause` of a failure and
//! the id of the call; a call that only changes WHICH INSTANCE HOLDS the volume and SUCCEEDS in
//! doing so — an attach, a detach — publishes NOTHING, so a rule pinned to such a call's name
//! receives nothing for it.** (An attach that FAILS is a different outcome, which AWS does
//! publish with the `result` `failed`; the attach and the detach below both succeed, which is
//! what the negative half is about.)
//!
//! [`crate::ec2_volume_attachment_calls_publish_no_notification`] pins that rule over a router
//! assembled inside the test process, with authentication off, on a runtime the test chose. The
//! emulator a client runs is a different configuration of the same code: the publication Amazon
//! EC2 makes is signed with the credentials THAT process vends, the outcome the clock owes a
//! volume is published from a task of its own on the binary's own multi-thread runtime,
//! EventBridge's delivery is authorized by the queue's own policy, and one process serves every
//! call. This suite is the one that pins the chain THERE, so a volume notification that is
//! delivered in-process and not on the started emulator is a failure a test reports rather than
//! one only a client sees.
//!
//! The negative is read against a live positive throughout: the unpinned rule receives the
//! volume's own lifecycle outcomes while the pinned one receives nothing, and the pinned rule is
//! then RE-PATTERNED to a call that IS published, which proves the rule, its target and the
//! queue's resource policy were live all along and that its pattern is what withheld the
//! envelopes.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::Started;
use crate::query_wire::{element, elements};

/// The Region the started emulator's calls are signed for, which is the `region` the envelopes
/// must report. It must stay the one [`Started`] signs with.
const REGION: &str = "us-east-1";

/// The zone the subnet, the instance and every volume of this suite sit in: "the volume and
/// instance must be within the same Availability Zone" (`AttachVolumeRequest$VolumeId`).
const ZONE: &str = "us-east-1a";

/// What the envelope says about itself, spelled out here rather than imported from the service
/// crate, so a wrong constant in the implementation cannot make this suite pass.
const EVENT_SOURCE: &str = "aws.ec2";
const VOLUME_NOTIFICATION: &str = "EBS Volume Notification";
const CREATE_VOLUME_EVENT: &str = "createVolume";
const DELETE_VOLUME_EVENT: &str = "deleteVolume";

/// The `detail.event` the PINNED rule names: the attach, which publishes nothing.
const ATTACH_VOLUME_EVENT: &str = "attachVolume";

/// The `result` each published outcome reports.
const AVAILABLE: &str = "available";
const DELETED: &str = "deleted";

/// The volume state an attached volume reports, and the attachment state an attach settles in.
const IN_USE: &str = "in-use";
const ATTACHED: &str = "attached";

/// The public Systems Manager parameter a client resolves the Amazon Linux 2023 image id
/// through, which is the image the instance here is launched from.
const AL2023_PARAMETER: &str =
    "/aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64";

/// The instance type the launch asks for.
const INSTANCE_TYPE: &str = "t3.micro";

/// The device the attachment is exposed at.
const DEVICE: &str = "/dev/sdf";

/// The service principal EventBridge delivers to a queue target as, which is what the queue's
/// own resource policy has to allow.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";

/// How long a leg waits for what it waits for, and how often it looks.
///
/// Generous on purpose: every wait is on a CONDITION, looked for again until it holds, so a fast
/// machine never waits the whole span and a loaded one is given room to spend.
const DELIVERY_DEADLINE: Duration = Duration::from_secs(120);
const LOOK_INTERVAL: Duration = Duration::from_millis(200);

/// How many further reads a leg makes when asserting that nothing MORE arrives, so a delivery
/// that arrives late still fails the leg.
const HELD_READS: usize = 5;

/// One `X-Amz-Target` RPC call over the started emulator's signed-call plumbing, which must
/// answer 200.
fn rpc_ok(
    emulator: &Started,
    case: &str,
    signing_name: &str,
    target: &str,
    content_type: &str,
    body: &Value,
) -> Value {
    let (status, text) = emulator.rpc(signing_name, target, content_type, body);
    let parsed: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {target}, got {status} with {parsed}; the \
         log:\n{}",
        emulator.log()
    );
    parsed
}

/// One EventBridge call that must answer 200.
fn events(emulator: &Started, case: &str, operation: &str, body: &Value) -> Value {
    rpc_ok(
        emulator,
        case,
        "events",
        &format!("AWSEvents.{operation}"),
        "application/x-amz-json-1.1",
        body,
    )
}

/// One Amazon SQS call that must answer 200.
fn sqs(emulator: &Started, case: &str, operation: &str, body: &Value) -> Value {
    rpc_ok(
        emulator,
        case,
        "sqs",
        &format!("AmazonSQS.{operation}"),
        "application/x-amz-json-1.0",
        body,
    )
}

/// One Systems Manager call that must answer 200.
fn ssm(emulator: &Started, case: &str, operation: &str, body: &Value) -> Value {
    rpc_ok(
        emulator,
        case,
        "ssm",
        &format!("AmazonSSM.{operation}"),
        "application/x-amz-json-1.1",
        body,
    )
}

/// One Amazon EC2 call that must answer 200, as its XML body.
fn ec2(emulator: &Started, case: &str, action: &str, params: &[(&str, &str)]) -> String {
    let (status, text) = emulator.form_call("ec2", "2016-11-15", action, params);
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from Amazon EC2 {action}, got {status} with {text}; \
         the log:\n{}",
        emulator.log()
    );
    text
}

/// A string member of a JSON answer, or a panic naming the case and what came back.
fn member(case: &str, body: &Value, pointer: &str) -> String {
    body.pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected {pointer} in {body}"))
        .to_string()
}

/// An ENABLED rule called `name` on the default bus carrying `pattern`; answers its ARN.
fn put_rule(emulator: &Started, case: &str, name: &str, pattern: &Value) -> String {
    let created = events(
        emulator,
        case,
        "PutRule",
        &json!({
            "Name": name,
            "State": "ENABLED",
            "EventPattern": pattern.to_string(),
        }),
    );
    member(case, &created, "/RuleArn")
}

/// That rule with a queue of its own as its one target; answers the queue's url.
fn rule_with_queue(emulator: &Started, case: &str, name: &str, pattern: &Value) -> String {
    let rule_arn = put_rule(emulator, case, name, pattern);
    let queue = sqs(emulator, case, "CreateQueue", &json!({ "QueueName": name }));
    let url = member(case, &queue, "/QueueUrl");
    let attributes = sqs(
        emulator,
        case,
        "GetQueueAttributes",
        &json!({ "QueueUrl": &url, "AttributeNames": ["QueueArn"] }),
    );
    let queue_arn = member(case, &attributes, "/Attributes/QueueArn");
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": EVENTS_PRINCIPAL },
            "Action": "sqs:SendMessage",
            "Resource": &queue_arn,
            "Condition": { "ArnEquals": { "aws:SourceArn": &rule_arn } },
        }],
    })
    .to_string();
    sqs(
        emulator,
        case,
        "SetQueueAttributes",
        &json!({ "QueueUrl": &url, "Attributes": { "Policy": policy } }),
    );
    let targets = events(
        emulator,
        case,
        "PutTargets",
        &json!({
            "Rule": name,
            "Targets": [{ "Id": "sqs-target", "Arn": &queue_arn }],
        }),
    );
    assert_eq!(
        targets["FailedEntryCount"],
        json!(0),
        "case {case:?}: PutTargets reported a failed entry: {targets}"
    );
    url
}

/// Every envelope waiting on the queue at `url`, deleting what it hands over.
fn drain(emulator: &Started, case: &str, url: &str) -> Vec<Value> {
    let received = sqs(
        emulator,
        case,
        "ReceiveMessage",
        &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 }),
    );
    let messages = received["Messages"].as_array().cloned().unwrap_or_default();
    let mut envelopes = Vec::with_capacity(messages.len());
    for message in &messages {
        let body = message["Body"].as_str().unwrap_or_default();
        envelopes.push(serde_json::from_str::<Value>(body).unwrap_or_else(|error| {
            panic!("case {case:?}: the body is not an event envelope ({error}): {body}")
        }));
        if let Some(handle) = message["ReceiptHandle"].as_str() {
            sqs(
                emulator,
                case,
                "DeleteMessage",
                &json!({ "QueueUrl": url, "ReceiptHandle": handle }),
            );
        }
    }
    envelopes
}

/// Whether `envelope` names `volume_arn` in its `resources`.
fn names_volume(envelope: &Value, volume_arn: &str) -> bool {
    envelope["resources"].as_array().is_some_and(|resources| {
        resources
            .iter()
            .any(|resource| resource.as_str() == Some(volume_arn))
    })
}

/// The envelopes on the queue at `url` that name `volume_arn` and report `event`, looked for
/// until the deadline passes rather than waited out. Everything else drained on the way is
/// handed back, so no other leg's envelope is lost to this poll.
fn delivered_for(
    emulator: &Started,
    case: &str,
    url: &str,
    volume_arn: &str,
    event: &str,
) -> (Vec<Value>, Vec<Value>) {
    let giving_up_at = Instant::now() + DELIVERY_DEADLINE;
    let mut mine: Vec<Value> = Vec::new();
    let mut others: Vec<Value> = Vec::new();
    loop {
        for envelope in drain(emulator, case, url) {
            if names_volume(&envelope, volume_arn) && envelope["detail"]["event"] == json!(event) {
                mine.push(envelope);
            } else {
                others.push(envelope);
            }
        }
        if !mine.is_empty() {
            return (mine, others);
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: an {event} notification for {volume_arn} must reach the rule's \
             queue, drained {others:?} instead; the log:\n{}",
            emulator.log()
        );
        std::thread::sleep(LOOK_INTERVAL);
    }
}

/// Look at `volume_id` until its report holds every state in `expected` and none in
/// `forbidden`, so the call made next is made then and not before.
fn until_volume(
    emulator: &Started,
    case: &str,
    volume_id: &str,
    expected: &[&str],
    forbidden: &[&str],
) {
    let giving_up_at = Instant::now() + DELIVERY_DEADLINE;
    loop {
        let body = ec2(emulator, case, "DescribeVolumes", &[("VolumeId.1", volume_id)]);
        let states = elements(&body, "status");
        let holds_every = expected
            .iter()
            .all(|state| states.iter().any(|got| got == state));
        let holds_none = forbidden
            .iter()
            .all(|state| !states.iter().any(|got| got == state));
        if holds_every && holds_none {
            return;
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: {volume_id} must report {expected:?} and none of {forbidden:?}, got \
             {states:?} in {body}; the log:\n{}",
            emulator.log()
        );
        std::thread::sleep(LOOK_INTERVAL);
    }
}

/// Every member a volume-lifecycle envelope carries, asserted off the one envelope `envelope`.
fn assert_lifecycle_envelope(case: &str, envelope: &Value, event: &str, result: &str) {
    assert_eq!(
        envelope["source"],
        json!(EVENT_SOURCE),
        "case {case:?}: expected the source {EVENT_SOURCE}, got {envelope}"
    );
    assert_eq!(
        envelope["detail-type"],
        json!(VOLUME_NOTIFICATION),
        "case {case:?}: expected the detail-type {VOLUME_NOTIFICATION}, got {envelope}"
    );
    assert_eq!(
        envelope["region"],
        json!(REGION),
        "case {case:?}: the outcome is published in the call's Region, got {envelope}"
    );
    assert_eq!(
        envelope["resources"].as_array().map(Vec::len),
        Some(1),
        "case {case:?}: the envelope names the one volume it is about, got {envelope}"
    );
    let detail = &envelope["detail"];
    assert_eq!(
        detail["event"],
        json!(event),
        "case {case:?}: expected the event {event}, got {envelope}"
    );
    assert_eq!(
        detail["result"],
        json!(result),
        "case {case:?}: expected the result {result}, got {envelope}"
    );
    assert_eq!(
        detail["cause"],
        json!(""),
        "case {case:?}: an outcome that did not fail carries no cause, got {envelope}"
    );
    assert!(
        !detail["request-id"].as_str().unwrap_or_default().is_empty(),
        "case {case:?}: the outcome names the call it belongs to, got {envelope}"
    );
}

/// RULE: on the emulator a client starts, a volume's own lifecycle outcomes reach an unpinned
/// rule's queue and the attach and the detach of that volume reach nothing — the rule pinned to
/// the attach staying empty until it is re-patterned to a call that IS published.
#[test]
fn volume_lifecycle_outcomes_reach_their_rule_and_attachment_calls_publish_none() {
    let setup = "the volume notification wiring on a started emulator";
    let emulator = Started::start();

    // The unpinned rule: every volume notification of this source, which is the live positive
    // the negative below is read against.
    let every_url = rule_with_queue(
        &emulator,
        setup,
        "started-ec2-volume-lifecycle",
        &json!({ "source": [EVENT_SOURCE], "detail-type": [VOLUME_NOTIFICATION] }),
    );
    // The pinned rule: the same source and detail-type, pinned to the ATTACH — a call that
    // publishes nothing, so this queue stays empty.
    let pinned_name = "started-ec2-volume-attach-pinned";
    let pinned_url = rule_with_queue(
        &emulator,
        setup,
        pinned_name,
        &json!({
            "source": [EVENT_SOURCE],
            "detail-type": [VOLUME_NOTIFICATION],
            "detail": { "event": [ATTACH_VOLUME_EVENT] },
        }),
    );

    // The network and the instance the volume is attached to, created through Amazon EC2 itself
    // and launched from the image Systems Manager resolves for a client.
    let vpc = element(
        &ec2(&emulator, setup, "CreateVpc", &[("CidrBlock", "10.97.0.0/16")]),
        "vpcId",
    );
    let subnet = element(
        &ec2(
            &emulator,
            setup,
            "CreateSubnet",
            &[
                ("VpcId", &vpc),
                ("CidrBlock", "10.97.1.0/24"),
                ("AvailabilityZone", ZONE),
            ],
        ),
        "subnetId",
    );
    let group = element(
        &ec2(
            &emulator,
            setup,
            "CreateSecurityGroup",
            &[
                ("VpcId", &vpc),
                ("GroupName", "started-ec2-volume-attachments"),
                ("GroupDescription", "the instance the volume is attached to"),
            ],
        ),
        "groupId",
    );
    let resolved = ssm(
        &emulator,
        setup,
        "GetParameter",
        &json!({ "Name": AL2023_PARAMETER }),
    );
    let image = member(setup, &resolved, "/Parameter/Value");
    let instance = element(
        &ec2(
            &emulator,
            setup,
            "RunInstances",
            &[
                ("ImageId", &image),
                ("InstanceType", INSTANCE_TYPE),
                ("SubnetId", &subnet),
                ("SecurityGroupId.1", &group),
                ("MinCount", "1"),
                ("MaxCount", "1"),
            ],
        ),
        "instanceId",
    );
    let giving_up_at = Instant::now() + DELIVERY_DEADLINE;
    loop {
        let body = ec2(
            &emulator,
            setup,
            "DescribeInstances",
            &[("InstanceId.1", &instance)],
        );
        if elements(&body, "name").iter().any(|name| name == "running") {
            break;
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {setup:?}: {instance} must reach running before a volume is attached to it, \
             got {body}; the log:\n{}",
            emulator.log()
        );
        std::thread::sleep(LOOK_INTERVAL);
    }

    // The volume, and the create outcome the unpinned rule must receive.
    let case = "one volume created, attached and detached";
    let created = ec2(
        &emulator,
        case,
        "CreateVolume",
        &[
            ("AvailabilityZone", ZONE),
            ("VolumeType", "gp3"),
            ("Size", "4"),
        ],
    );
    let volume_id = element(&created, "volumeId");
    let volume_arn = element(&created, "volumeArn");
    let (delivered, _others) = delivered_for(
        &emulator,
        case,
        &every_url,
        &volume_arn,
        CREATE_VOLUME_EVENT,
    );
    // Only this volume's own envelopes are the subject: an envelope about any OTHER volume of
    // the account — the instance's own root volume, say — is another rule's row, not a failure
    // of this one.
    assert_eq!(
        delivered.len(),
        1,
        "case {case:?}: exactly one {CREATE_VOLUME_EVENT} outcome is published for {volume_id}, \
         got {delivered:?}"
    );
    assert_lifecycle_envelope(case, &delivered[0], CREATE_VOLUME_EVENT, AVAILABLE);

    // The attach and the detach: the volume changes holder, and nothing about its own lifecycle
    // happens.
    until_volume(&emulator, case, &volume_id, &[AVAILABLE], &[]);
    ec2(
        &emulator,
        case,
        "AttachVolume",
        &[
            ("VolumeId", &volume_id),
            ("InstanceId", &instance),
            ("Device", DEVICE),
        ],
    );
    until_volume(&emulator, case, &volume_id, &[IN_USE, ATTACHED], &[]);
    ec2(
        &emulator,
        case,
        "DetachVolume",
        &[
            ("VolumeId", &volume_id),
            ("InstanceId", &instance),
            ("Device", DEVICE),
        ],
    );
    until_volume(
        &emulator,
        case,
        &volume_id,
        &[AVAILABLE],
        &[IN_USE, ATTACHED],
    );

    // The NEGATIVE, over a run of reads so a late publication still fails the leg.
    for read in 0..HELD_READS {
        for envelope in drain(&emulator, case, &every_url) {
            assert!(
                !names_volume(&envelope, &volume_arn),
                "case {case:?}, read {read}: the attach and the detach of {volume_id} publish \
                 nothing, got {envelope}"
            );
        }
        let pinned = drain(&emulator, case, &pinned_url);
        assert!(
            pinned.is_empty(),
            "case {case:?}, read {read}: a rule pinned to {ATTACH_VOLUME_EVENT} receives \
             nothing, got {pinned:?}"
        );
        std::thread::sleep(LOOK_INTERVAL);
    }

    // The OTHER lifecycle outcome, so "nothing arrived" is never the reading of the negative
    // above: a volume leaving the account is published, and the pinned rule still takes none of
    // it.
    ec2(
        &emulator,
        case,
        "DeleteVolume",
        &[("VolumeId", &volume_id)],
    );
    let (deleted, _) = delivered_for(
        &emulator,
        case,
        &every_url,
        &volume_arn,
        DELETE_VOLUME_EVENT,
    );
    assert_eq!(
        deleted.len(),
        1,
        "case {case:?}: exactly one {DELETE_VOLUME_EVENT} outcome is published for {volume_id}, \
         got {deleted:?}"
    );
    assert_lifecycle_envelope(case, &deleted[0], DELETE_VOLUME_EVENT, DELETED);
    let pinned = drain(&emulator, case, &pinned_url);
    assert!(
        pinned.is_empty(),
        "case {case:?}: a rule pinned to {ATTACH_VOLUME_EVENT} takes no other call's outcome, \
         got {pinned:?}"
    );

    // THE REPAIR the negative is only trustworthy with: re-patterned to a call that IS
    // published, the same rule starts delivering.
    let repair = "the pinned rule re-patterned to a published call";
    put_rule(
        &emulator,
        repair,
        pinned_name,
        &json!({
            "source": [EVENT_SOURCE],
            "detail-type": [VOLUME_NOTIFICATION],
            "detail": { "event": [CREATE_VOLUME_EVENT] },
        }),
    );
    let repaired = ec2(
        &emulator,
        repair,
        "CreateVolume",
        &[
            ("AvailabilityZone", ZONE),
            ("VolumeType", "gp2"),
            ("Size", "4"),
        ],
    );
    let repaired_arn = element(&repaired, "volumeArn");
    let (delivered, _) = delivered_for(
        &emulator,
        repair,
        &pinned_url,
        &repaired_arn,
        CREATE_VOLUME_EVENT,
    );
    assert_eq!(
        delivered.len(),
        1,
        "case {repair:?}: the re-patterned rule delivers the outcome it now names, got \
         {delivered:?}"
    );
    assert_lifecycle_envelope(repair, &delivered[0], CREATE_VOLUME_EVENT, AVAILABLE);
}

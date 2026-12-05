// SPDX-License-Identifier: CC0-1.0

//! The two-launching-hook `CompleteLifecycleAction` round trip, driven against the emulator a
//! client STARTS: the built binary, on its own port, with request authentication on, reached
//! over TLS with SigV4-signed calls.
//!
//! RULE: while an Auto Scaling group carries lifecycle hooks for the transition one of its
//! instances is taking, that instance is parked in the transition's wait state and stays there
//! until EVERY outstanding lifecycle action of that instance is resolved — one
//! `CompleteLifecycleAction` resolves ONLY the action of the hook it names, a call addressing an
//! action that is already resolved is refused with HTTP 400, the Query code `ValidationError` and
//! the sentence "No active Lifecycle Action found with instance ID <InstanceId> and HookName
//! <LifecycleHookName>" (fixed text, both values taken from the request) and releases nothing,
//! and the LAST resolution admits that same instance to `InService`, running in Amazon EC2.
//!
//! The sibling suites in the service crate pin that rule in process, on a router assembled inside
//! the test binary with authentication off. The emulator a client RUNS is a different
//! configuration of the same code — the calls are signed and verified, the launch source is an
//! Amazon EC2 launch template naming the image the published Systems Manager alias resolves to,
//! the placement is made of subnets of the account's own default VPC, and every transition is
//! settled on the binary's own runtime by a task that outlives the request that armed the clock —
//! so this suite is the one that pins the whole round trip THERE: a hold that is observable in
//! process and not on the started emulator is a failure a test reports rather than one only a
//! client polling the group sees.
//!
//! The table spans what the rule generalises over: HOW MANY hooks hold the one launch (one, two,
//! three) and in WHICH ORDER their actions are resolved (the order they were installed in, and
//! the reverse). Starting the binary costs what starting the emulator costs, so every row is
//! driven against ONE started emulator, each row with a group and hooks of its own. Every wait is
//! on a CONDITION under a generous deadline; nothing here asserts how fast the emulator answers.

use std::time::{Duration, Instant};

use serde_json::json;

use crate::cfn_deployed_pipeline_on_a_started_emulator::Started;
use crate::query_wire::{block_of, element, elements, items_of, pairs_of, unescape};

/// The published Systems Manager alias a client reads the current Amazon Linux image id from,
/// which is what the launch template below names.
const IMAGE_ALIAS: &str = "/aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64";

/// The launch template every group of this suite launches from, and the instance type it names.
const TEMPLATE: &str = "emu-started-asg-two-hooks";
const INSTANCE_TYPE: &str = "t3.micro";

/// The transition the hooks hold, the result every callback carries, and the two `LifecycleState`
/// values the round trip passes through — spelled out here rather than imported from the service
/// crate, so a wrong constant in the implementation cannot make this suite pass.
const LAUNCHING: &str = "autoscaling:EC2_INSTANCE_LAUNCHING";
const CONTINUE: &str = "CONTINUE";
const PENDING_WAIT: &str = "Pending:Wait";
const IN_SERVICE: &str = "InService";

/// What Amazon EC2 reports for an instance it has finished starting.
const EC2_RUNNING: &str = "running";

/// The `HeartbeatTimeout` every hook here states, inside the published range ("The range is from
/// 30 to 7200 seconds", `smithy_query(query="operation",operation="PutLifecycleHook")`) and far
/// longer than this suite runs, so no hold of it is ever resolved by its own deadline.
const HEARTBEAT_TIMEOUT: &str = "3600";

/// The Query error code a semantic refusal of `CompleteLifecycleAction` carries.
const VALIDATION_ERROR: &str = "ValidationError";

/// How long any one condition is waited for, and how often it is looked at. Generous next to the
/// work one capacity change makes, because what is waited for is the CONDITION and this is only
/// the backstop that turns a condition which never holds into a failed assertion.
const DEADLINE: Duration = Duration::from_secs(90);
const LOOK_INTERVAL: Duration = Duration::from_millis(100);

/// How many times a row LOOKS AGAIN at an instance that must stay held before it accepts that the
/// hold is standing. A re-read loop rather than a measurement of time: each look reads the group
/// again and asserts what it reports, so the row fails on the first look that finds the instance
/// released.
const HELD_LOOKS: usize = 5;

/// One Amazon EC2 call over its ec2Query wire, which must answer 200.
fn ec2(emulator: &Started, case: &str, action: &str, params: &[(&str, &str)]) -> String {
    let (status, body) = emulator.form_call("ec2", "2016-11-15", action, params);
    assert_eq!(
        status, 200,
        "case {case:?}: Amazon EC2 {action} must be served, got HTTP {status} with {body}"
    );
    body
}

/// One Auto Scaling call over its awsQuery wire, with whatever status it answered.
fn autoscaling_answering(
    emulator: &Started,
    action: &str,
    params: &[(&str, &str)],
) -> (u16, String) {
    emulator.form_call("autoscaling", "2011-01-01", action, params)
}

/// One Auto Scaling call that must answer 200.
fn autoscaling(emulator: &Started, case: &str, action: &str, params: &[(&str, &str)]) -> String {
    let (status, body) = autoscaling_answering(emulator, action, params);
    assert_eq!(
        status, 200,
        "case {case:?}: {action} must be served, got HTTP {status} with {body}; the emulator's \
         log:\n{}",
        emulator.log()
    );
    body
}

/// The image id the published alias resolves to, read the way a client that cannot hardcode a
/// per-Region AMI id reads it.
fn published_image_id(emulator: &Started, case: &str) -> String {
    let (status, text) = emulator.rpc(
        "ssm",
        "AmazonSSM.GetParameter",
        "application/x-amz-json-1.1",
        &json!({ "Name": IMAGE_ALIAS }),
    );
    assert_eq!(
        status, 200,
        "case {case:?}: GetParameter({IMAGE_ALIAS}) must be served, got HTTP {status} with {text}"
    );
    let answered: serde_json::Value = serde_json::from_str(&text).unwrap_or(serde_json::Value::Null);
    answered["Parameter"]["Value"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no published image id in {answered}"))
        .to_string()
}

/// Two subnets of the account's own default VPC, discovered the way a client that created no
/// network of its own discovers them.
fn default_vpc_subnets(emulator: &Started, case: &str) -> Vec<String> {
    let vpcs = ec2(
        emulator,
        case,
        "DescribeVpcs",
        &[("Filter.1.Name", "isDefault"), ("Filter.1.Value.1", "true")],
    );
    let vpc = element(&vpcs, "vpcId");
    let subnets = ec2(
        emulator,
        case,
        "DescribeSubnets",
        &[("Filter.1.Name", "vpc-id"), ("Filter.1.Value.1", &vpc)],
    );
    items_of(&subnets)
        .into_iter()
        .filter_map(|item| elements(item, "subnetId").into_iter().next())
        .collect()
}

/// The `LifecycleState` the group reports for each instance it holds, read inside its own
/// `Instances` list so each state is paired with the instance it belongs to.
fn reported_states(
    emulator: &Started,
    case: &str,
    group: &str,
) -> std::collections::BTreeMap<String, String> {
    let body = autoscaling(
        emulator,
        case,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", group)],
    );
    pairs_of(&body, "InstanceId", "LifecycleState")
}

/// Look at the group until it reports exactly one instance, in `state`, and answer that
/// instance's id.
fn settles_at_one(emulator: &Started, case: &str, group: &str, state: &str) -> String {
    let giving_up_at = Instant::now() + DEADLINE;
    loop {
        let states = reported_states(emulator, case, group);
        if states.len() == 1 {
            if let Some((id, reported)) = states.iter().next() {
                if reported == state {
                    return id.clone();
                }
            }
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: expected the group to report exactly one instance in {state:?} inside \
             {DEADLINE:?}, got {states:?}; the emulator's log:\n{}",
            emulator.log()
        );
        std::thread::sleep(LOOK_INTERVAL);
    }
}

/// Assert the group goes on reporting `instance_id` in `state` — and holds no other instance —
/// over a run of re-reads.
fn stays_at(emulator: &Started, case: &str, group: &str, instance_id: &str, state: &str) {
    for look in 0..HELD_LOOKS {
        let states = reported_states(emulator, case, group);
        assert_eq!(
            states.get(instance_id).map(String::as_str),
            Some(state),
            "case {case:?}, look {look}: {instance_id} must stay {state:?}, got {states:?}"
        );
        assert_eq!(
            states.len(),
            1,
            "case {case:?}, look {look}: the held launch must not be joined by another instance, \
             got {states:?}"
        );
        std::thread::sleep(LOOK_INTERVAL);
    }
}

/// One `CompleteLifecycleAction` naming `hook` and the instance, with whatever status it answered
/// and the `(code, message)` of a refusal.
fn callback(
    emulator: &Started,
    group: &str,
    hook: &str,
    instance_id: &str,
) -> (u16, String, String) {
    let (status, body) = autoscaling_answering(
        emulator,
        "CompleteLifecycleAction",
        &[
            ("AutoScalingGroupName", group),
            ("LifecycleHookName", hook),
            ("LifecycleActionResult", CONTINUE),
            ("InstanceId", instance_id),
        ],
    );
    let code = elements(&body, "Code").into_iter().next().unwrap_or_default();
    let message = elements(&body, "Message")
        .into_iter()
        .next()
        .map(|text| unescape(&text))
        .unwrap_or_default();
    (status, code, message)
}

/// What Amazon EC2 reports one instance's state as — the service that OWNS the instance is what
/// says whether it is running.
fn ec2_state(emulator: &Started, case: &str, instance_id: &str) -> String {
    let described = ec2(
        emulator,
        case,
        "DescribeInstances",
        &[("InstanceId.1", instance_id)],
    );
    // Read inside the instance's own `instanceState` block, so the state is the one Amazon EC2
    // reports for the instance rather than whatever else the description names.
    block_of(&described, "instanceState")
        .map(|state| element(state, "name"))
        .unwrap_or_default()
}

/// One row: how many hooks hold the launch, and the order their actions are resolved in.
struct Row {
    case: &'static str,
    /// The hooks installed on the group, in installation order.
    hooks: &'static [&'static str],
    /// The positions in `hooks` the callbacks are made in: a permutation of its indices.
    order: &'static [usize],
}

/// RULE: on the emulator a client starts, a launch held by lifecycle hooks is parked at
/// `Pending:Wait` and stays there until the LAST of its outstanding actions is resolved; a
/// callback replayed on an action already resolved is refused with the `ValidationError` sentence
/// naming the request's own instance id and hook name, and releases nothing.
#[test]
fn a_held_launch_outlives_every_callback_but_the_last() {
    let emulator = Started::start();
    let case = "the started emulator";
    let image = published_image_id(&emulator, case);
    let subnets = default_vpc_subnets(&emulator, case);
    assert!(
        subnets.len() >= 2,
        "case {case:?}: the account's default VPC must publish two subnets to place a group over, \
         got {subnets:?}"
    );
    let placement = subnets[..2].join(",");
    ec2(
        &emulator,
        case,
        "CreateLaunchTemplate",
        &[
            ("LaunchTemplateName", TEMPLATE),
            ("LaunchTemplateData.ImageId", &image),
            ("LaunchTemplateData.InstanceType", INSTANCE_TYPE),
        ],
    );

    let rows = [
        Row {
            case: "one hook",
            hooks: &["hook-a"],
            order: &[0],
        },
        Row {
            case: "two hooks, resolved in the order they were installed",
            hooks: &["hook-a", "hook-b"],
            order: &[0, 1],
        },
        Row {
            case: "three hooks, resolved in reverse installation order",
            hooks: &["hook-a", "hook-b", "hook-c"],
            order: &[2, 1, 0],
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let group = format!("emu-started-two-hooks-{index}");
        autoscaling(
            &emulator,
            case,
            "CreateAutoScalingGroup",
            &[
                ("AutoScalingGroupName", &group),
                ("MinSize", "0"),
                ("MaxSize", "1"),
                ("DesiredCapacity", "0"),
                ("LaunchTemplate.LaunchTemplateName", TEMPLATE),
                ("VPCZoneIdentifier", &placement),
                ("HealthCheckGracePeriod", "0"),
            ],
        );
        for hook in row.hooks {
            autoscaling(
                &emulator,
                case,
                "PutLifecycleHook",
                &[
                    ("AutoScalingGroupName", &group),
                    ("LifecycleHookName", hook),
                    ("LifecycleTransition", LAUNCHING),
                    ("HeartbeatTimeout", HEARTBEAT_TIMEOUT),
                    ("DefaultResult", CONTINUE),
                ],
            );
        }
        let listed = autoscaling(
            &emulator,
            case,
            "DescribeLifecycleHooks",
            &[("AutoScalingGroupName", &group)],
        );
        let mut named = elements(&listed, "LifecycleHookName");
        named.sort();
        let mut installed: Vec<String> = row.hooks.iter().map(|h| (*h).to_string()).collect();
        installed.sort();
        assert_eq!(
            named, installed,
            "case {case:?}: every hook installed must be listed, got {listed}"
        );

        // The capacity change, and the launch it makes parked behind the hooks.
        autoscaling(
            &emulator,
            case,
            "SetDesiredCapacity",
            &[
                ("AutoScalingGroupName", &group),
                ("DesiredCapacity", "1"),
                ("HonorCooldown", "false"),
            ],
        );
        let instance = settles_at_one(&emulator, case, &group, PENDING_WAIT);
        stays_at(&emulator, case, &group, &instance, PENDING_WAIT);

        // One callback per hook. Every one but the last leaves the instance held, and every one
        // of them, replayed, is refused for the action it already resolved.
        let last = row.order.len() - 1;
        for (made, position) in row.order.iter().enumerate() {
            let hook = row.hooks[*position];
            let (status, code, message) = callback(&emulator, &group, hook, &instance);
            assert_eq!(
                (status, code.as_str(), message.as_str()),
                (200, "", ""),
                "case {case:?}: the callback of {hook:?} must be served, got HTTP {status} with \
                 {code:?} {message:?}"
            );
            let expected = format!(
                "No active Lifecycle Action found with instance ID {instance} and HookName {hook}"
            );
            if made < last {
                // The hold stands: the instance is still waiting on the hooks that have not
                // called back, so the replayed callback is refused under the hook that resolved.
                stays_at(&emulator, case, &group, &instance, PENDING_WAIT);
                let (status, code, message) = callback(&emulator, &group, hook, &instance);
                assert_eq!(
                    (status, code.as_str(), message.as_str()),
                    (400, VALIDATION_ERROR, expected.as_str()),
                    "case {case:?}: the callback of {hook:?} replayed on the action it consumed \
                     must be refused, got HTTP {status} with {code:?} {message:?}"
                );
                stays_at(&emulator, case, &group, &instance, PENDING_WAIT);
            }
        }

        // The last callback admits THAT instance — no replacement launch — and the service that
        // owns it reports it running.
        let admitted = settles_at_one(&emulator, case, &group, IN_SERVICE);
        assert_eq!(
            admitted, instance,
            "case {case:?}: the instance the hooks held is the one admitted to {IN_SERVICE:?}, \
             got {admitted}"
        );
        let giving_up_at = Instant::now() + DEADLINE;
        loop {
            let reported = ec2_state(&emulator, case, &instance);
            if reported == EC2_RUNNING {
                break;
            }
            assert!(
                Instant::now() < giving_up_at,
                "case {case:?}: Amazon EC2 must report {instance} {EC2_RUNNING:?} inside \
                 {DEADLINE:?}, got {reported:?}; the emulator's log:\n{}",
                emulator.log()
            );
            std::thread::sleep(LOOK_INTERVAL);
        }
    }
}

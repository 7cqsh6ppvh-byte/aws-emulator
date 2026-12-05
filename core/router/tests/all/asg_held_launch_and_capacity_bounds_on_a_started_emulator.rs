// SPDX-License-Identifier: CC0-1.0

//! The two round trips a client that bootstraps Auto Scaling instances makes, driven against
//! the emulator a customer STARTS: the built binary, on its own port, with request
//! authentication on, reached over TLS with SigV4-signed calls.
//!
//! RULE (1): while ANY `autoscaling:EC2_INSTANCE_LAUNCHING` lifecycle action of a launch is
//! outstanding, the instance that launch placed is reported in the launching wait state and
//! STAYS there however often the group is read; one `CompleteLifecycleAction` resolves only the
//! action of the hook it names, the same call repeated on an action already resolved is refused
//! (HTTP 400, `ValidationError`, the sentence naming the instance the request sent and the hook
//! it looked under) and resolves nothing, and resolving the LAST outstanding action admits THAT
//! SAME instance id to `InService`, which Amazon EC2 reports `running`.
//!
//! RULE (2): a capacity outside the bounds the group is configured with is refused (HTTP 400,
//! `ValidationError`, the sentence naming the capacity asked for and the bound it crossed) and
//! is not half carried out — the group keeps the capacity it held and exactly the members it
//! held — while a capacity the bounds DO admit is served and launches the shortfall, keeping
//! the members the group already had.
//!
//! The service crate pins both rules in process (`all/lifecycle_hook_execution.rs`,
//! `all/launching_hook_catches_the_next_call.rs`, `all/capacity_intent_refusals_move_nothing.rs`).
//! The emulator a client RUNS is a different configuration of the same code — the calls are
//! signed and verified, the group's launch source is an Amazon EC2 launch template this process
//! created from the image id the published Systems Manager alias resolves to, its placement is
//! made of subnets of the account's own default VPC, and every lifecycle transition is settled
//! on the binary's own runtime by a task that outlives the request that armed the clock — so
//! this suite is the one that pins the whole of both round trips THERE: a round trip that
//! completes in process and stalls on the started emulator is a failure a test reports rather
//! than one only a client polling the group sees.
//!
//! The tables span what the rules generalise over: HOW MANY launching hooks hold the launch
//! (one, two, three) and in which ORDER their callbacks come back, and for the bounds, WHICH
//! bound the capacity crosses (above the maximum, below the minimum), how FAR past it the
//! request reaches, and the bounds the group is configured with. A third case watches both
//! shapes over a long re-read loop, because what a client leans on is that a group nothing is
//! asking to move STANDS STILL: a hold no callback resolved goes on holding, and a group a
//! refused capacity left alone goes on reporting the capacity and the members it held.
//!
//! Starting the binary costs what starting the emulator costs, so every row is driven against
//! ONE started emulator, each row with a group of its own. Every wait is on a CONDITION under a
//! generous deadline, and every "it stays" is a count of LOOKS; nothing here asserts how fast
//! the emulator answers.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use serde_json::json;

use crate::cfn_deployed_pipeline_on_a_started_emulator::Started;
use crate::query_wire::{block_of, element, elements, items_of, members_of, unescape};

/// The launch template every group of this suite launches from, and the instance type it names.
const TEMPLATE: &str = "emu-started-asg-hold";
const INSTANCE_TYPE: &str = "t3.micro";

/// The published Systems Manager alias a client reads the current Amazon Linux image id from —
/// the way the recorded client names the image its launch template boots.
const IMAGE_ALIAS: &str = "/aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64";

/// The transition a launching hook is created for, and the two results a callback may carry,
/// spelled out here rather than imported from the service crate so a wrong constant in the
/// implementation cannot make this suite pass.
const LAUNCHING: &str = "autoscaling:EC2_INSTANCE_LAUNCHING";
const CONTINUE: &str = "CONTINUE";

/// The `HeartbeatTimeout` every hook here states: an hour, which is far longer than this suite
/// runs, so no hold here can be resolved by its own deadline instead of by a callback.
const HEARTBEAT_TIMEOUT: &str = "3600";

/// The `LifecycleState` values asserted below, spelled as the model's own
/// `com.amazonaws.autoscaling#LifecycleState` enum does.
const PENDING_WAIT: &str = "Pending:Wait";
const IN_SERVICE: &str = "InService";

/// What Amazon EC2 reports for an instance it has finished starting.
const EC2_RUNNING: &str = "running";

/// The wire error code a refused client request carries over the query protocol.
const VALIDATION_ERROR: &str = "ValidationError";

/// How long any one condition is waited for, and how often it is looked at. Generous next to the
/// span one launch of this emulator takes, because what is waited for is the CONDITION and this
/// is only the backstop that turns a condition which never holds into a failed assertion.
const DEADLINE: Duration = Duration::from_secs(90);
const LOOK_INTERVAL: Duration = Duration::from_millis(100);

/// How many times a row LOOKS AGAIN at a group nothing is asking to change before it accepts
/// that the group is standing still. A re-read loop rather than a measurement of time: each look
/// reads the group again and asserts what it reports, so the row fails on the first member the
/// group moves while nothing asked it to.
const STEADY_LOOKS: usize = 12;

/// The same, for the long watch a client that WAITS on a held launch makes: many more looks,
/// and a wait between them, so the loop spans the kind of window such a client watches over
/// rather than one burst of reads. Still a count of looks, so a faster or a slower host changes
/// only how long the loop takes, never what it asserts.
const WATCHED_LOOKS: usize = 80;
const WATCH_INTERVAL: Duration = Duration::from_millis(250);

/// One form-wire call that must answer 200.
fn form_call(
    emulator: &Started,
    case: &str,
    signing_name: &str,
    version: &str,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    let (status, text) = emulator.form_call(signing_name, version, action, params);
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {signing_name} {action}, got {status} with \
         {text}; the emulator's log:\n{}",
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

/// What Amazon EC2 reports as one instance's state, read inside that instance's own
/// `instanceState` block — the service that OWNS the instance is what says whether it runs.
fn ec2_instance_state(emulator: &Started, case: &str, instance_id: &str) -> String {
    let described = ec2(
        emulator,
        case,
        "DescribeInstances",
        &[("InstanceId.1", instance_id)],
    );
    let reported = block_of(&described, "instanceState").unwrap_or_else(|| {
        panic!("case {case:?}: Amazon EC2 must report a state for {instance_id}, got {described}")
    });
    element(reported, "name")
}

/// The `(code, message)` of a refused answer, with the message's escaped entities decoded.
fn refusal_of(body: &str) -> (String, String) {
    (element(body, "Code"), unescape(&element(body, "Message")))
}

/// The image id the published alias resolves to, read the way a client reads it.
fn published_image_id(emulator: &Started) -> String {
    let (status, text) = emulator.rpc(
        "ssm",
        "AmazonSSM.GetParameter",
        "application/x-amz-json-1.1",
        &json!({"Name": IMAGE_ALIAS}),
    );
    assert_eq!(
        status, 200,
        "the published image alias must resolve, got {status} with {text}"
    );
    let answered: serde_json::Value = serde_json::from_str(&text).unwrap_or(serde_json::Value::Null);
    answered["Parameter"]["Value"]
        .as_str()
        .unwrap_or_else(|| panic!("no published image id in {text}"))
        .to_string()
}

/// Two subnets of the account's own default VPC, discovered the way a client that created no
/// network of its own discovers them.
fn default_vpc_subnets(emulator: &Started) -> Vec<String> {
    let vpcs = ec2(
        emulator,
        "setup",
        "DescribeVpcs",
        &[("Filter.1.Name", "isDefault"), ("Filter.1.Value.1", "true")],
    );
    let vpc = element(&vpcs, "vpcId");
    let subnets = ec2(
        emulator,
        "setup",
        "DescribeSubnets",
        &[("Filter.1.Name", "vpc-id"), ("Filter.1.Value.1", &vpc)],
    );
    items_of(&subnets)
        .into_iter()
        .filter_map(|item| elements(item, "subnetId").into_iter().next())
        .collect()
}

/// What one group reports: the capacity it holds and each member paired with the
/// `LifecycleState` the group reports for it.
struct Reported {
    capacity: String,
    members: Vec<(String, String)>,
}

impl Reported {
    /// The ids the group reports, as a set — what "the instance set" of a row means.
    fn ids(&self) -> BTreeSet<String> {
        self.members.iter().map(|(id, _)| id.clone()).collect()
    }

    /// The state the group reports for `instance_id`, or `None` for one it no longer holds.
    fn state_of(&self, instance_id: &str) -> Option<&str> {
        self.members
            .iter()
            .find(|(id, _)| id == instance_id)
            .map(|(_, state)| state.as_str())
    }
}

/// Read `group` back over the wire, pairing each member with its own state.
fn reported(emulator: &Started, case: &str, group: &str) -> Reported {
    let body = autoscaling(
        emulator,
        case,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", group)],
    );
    let members = block_of(&body, "Instances")
        .map(|list| {
            members_of(list)
                .into_iter()
                .map(|member| (element(member, "InstanceId"), element(member, "LifecycleState")))
                .collect()
        })
        .unwrap_or_default();
    Reported {
        capacity: element(&body, "DesiredCapacity"),
        members,
    }
}

/// Look at `group` until it holds exactly `count` member(s), every one of them reported
/// `state`, and answer their ids; fail once [`DEADLINE`] has passed.
fn poll_until_members(
    emulator: &Started,
    case: &str,
    group: &str,
    state: &str,
    count: usize,
) -> Vec<String> {
    let giving_up_at = Instant::now() + DEADLINE;
    loop {
        let seen = reported(emulator, case, group);
        if seen.members.len() == count
            && seen.members.iter().all(|(_, reported)| reported == state)
        {
            return seen.members.into_iter().map(|(id, _)| id).collect();
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: expected {count} member(s) reported {state:?} inside {DEADLINE:?}, \
             got {:?} at capacity {:?}; the emulator's log:\n{}",
            seen.members,
            seen.capacity,
            emulator.log()
        );
        std::thread::sleep(LOOK_INTERVAL);
    }
}

/// Create the group `group` over `placement`, with the bounds and capacity stated.
fn create_group(
    emulator: &Started,
    case: &str,
    group: &str,
    placement: &str,
    min: i32,
    max: i32,
    desired: i32,
) {
    autoscaling(
        emulator,
        case,
        "CreateAutoScalingGroup",
        &[
            ("AutoScalingGroupName", group),
            ("MinSize", &min.to_string()),
            ("MaxSize", &max.to_string()),
            ("DesiredCapacity", &desired.to_string()),
            ("LaunchTemplate.LaunchTemplateName", TEMPLATE),
            ("VPCZoneIdentifier", placement),
            ("HealthCheckGracePeriod", "0"),
        ],
    );
}

/// Store one launching hook on `group`, and assert the group lists it.
fn put_launching_hook(emulator: &Started, case: &str, group: &str, hook: &str) {
    autoscaling(
        emulator,
        case,
        "PutLifecycleHook",
        &[
            ("AutoScalingGroupName", group),
            ("LifecycleHookName", hook),
            ("LifecycleTransition", LAUNCHING),
            ("HeartbeatTimeout", HEARTBEAT_TIMEOUT),
            ("DefaultResult", CONTINUE),
        ],
    );
}

/// One `CompleteLifecycleAction` for `hook` naming `instance_id`, answered with its status and
/// body — the call both the accepted and the replayed row make.
fn complete(
    emulator: &Started,
    group: &str,
    hook: &str,
    instance_id: &str,
) -> (u16, String) {
    emulator.form_call(
        "autoscaling",
        "2011-01-01",
        "CompleteLifecycleAction",
        &[
            ("AutoScalingGroupName", group),
            ("LifecycleHookName", hook),
            ("LifecycleActionResult", CONTINUE),
            ("InstanceId", instance_id),
        ],
    )
}

/// The sentence a callback addressed at an action the group holds for the named instance under
/// no such hook is refused with.
///
/// Written out here rather than taken from the implementation — a case that re-used the
/// service's own literal would assert nothing about it — as fixed text around the two values the
/// request sent.
fn no_active_action_sentence(instance_id: &str, hook: &str) -> String {
    format!("No active Lifecycle Action found with instance ID {instance_id} and HookName {hook}")
}

/// The sentence a callback addressed at an instance the group holds no action for AT ALL is
/// refused with: the hook cannot be the half of the address that matched nothing, so the
/// sentence names the instance alone. Written out here for the same reason.
fn no_action_at_all_sentence(instance_id: &str) -> String {
    format!("No active Lifecycle Action found with instance ID {instance_id}")
}

/// The sentence a capacity outside the group's bounds is refused with, as fixed text around the
/// capacity the request asked for and the bound of the group it crossed. Written out here for
/// the same reason.
fn capacity_bound_sentence(requested: i32, relation: &str, bound: i32) -> String {
    format!("New SetDesiredCapacity value {requested} is {relation} value {bound} for the AutoScalingGroup.")
}

/// One row of rule 1: how many launching hooks hold the launch, and the order their callbacks
/// come back in.
struct HoldRow {
    case: &'static str,
    /// The hooks installed before the capacity change, in the order they are stored.
    hooks: &'static [&'static str],
    /// The hooks' positions in `hooks`, in the order their callbacks are sent — the last of
    /// them being the one whose callback admits the instance.
    callbacks: &'static [usize],
}

/// RULE 1: on the emulator a client starts, a launch held by launching lifecycle hooks is
/// visibly held until the LAST of its actions is resolved, a callback replayed on an action
/// already resolved is refused and releases nothing, and the last callback admits that same
/// instance.
#[test]
fn a_held_launch_stays_held_until_the_last_callback_admits_it() {
    let emulator = Started::start();
    let subnets = default_vpc_subnets(&emulator);
    assert!(
        subnets.len() >= 2,
        "the account's default VPC must publish two subnets to place a group over, got \
         {subnets:?}"
    );
    let image = published_image_id(&emulator);
    ec2(
        &emulator,
        "setup",
        "CreateLaunchTemplate",
        &[
            ("LaunchTemplateName", TEMPLATE),
            ("LaunchTemplateData.ImageId", &image),
            ("LaunchTemplateData.InstanceType", INSTANCE_TYPE),
        ],
    );

    let rows = [
        HoldRow {
            case: "one hook, its own callback admitting the instance",
            hooks: &["hook-a"],
            callbacks: &[0],
        },
        HoldRow {
            case: "two hooks, the first stored called back first",
            hooks: &["hook-a", "hook-b"],
            callbacks: &[0, 1],
        },
        HoldRow {
            case: "two hooks, the second stored called back first",
            hooks: &["hook-a", "hook-b"],
            callbacks: &[1, 0],
        },
        HoldRow {
            case: "three hooks, called back out of the order they were stored",
            hooks: &["hook-a", "hook-b", "hook-c"],
            callbacks: &[1, 2, 0],
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let group = format!("emu-started-asg-hold-{index}");
        let placement = subnets[..2].join(",");
        create_group(&emulator, case, &group, &placement, 0, 1, 0);
        for hook in row.hooks {
            put_launching_hook(&emulator, case, &group, hook);
        }
        let listed = autoscaling(
            &emulator,
            case,
            "DescribeLifecycleHooks",
            &[("AutoScalingGroupName", &group)],
        );
        let named = elements(&listed, "LifecycleHookName");
        for hook in row.hooks {
            assert!(
                named.iter().any(|listed| listed == hook),
                "case {case:?}: the group must list the hook {hook:?} it was given, got {named:?}"
            );
        }

        // ---- the launch the capacity change asks for, held at the launching wait state ----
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
        let held = poll_until_members(&emulator, case, &group, PENDING_WAIT, 1);
        let instance = held
            .first()
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: one held member must be reported"));

        for (sent, hook_at) in row.callbacks.iter().enumerate() {
            let hook = row.hooks[*hook_at];
            let last = sent + 1 == row.callbacks.len();
            let (status, body) = complete(&emulator, &group, hook, &instance);
            assert_eq!(
                status, 200,
                "case {case:?}: the callback for {hook:?} must be served, got {status} with \
                 {body}; the emulator's log:\n{}",
                emulator.log()
            );

            // The SAME call again addresses an action this group no longer holds under that
            // hook: it is refused, and the refusal resolves nothing.
            let (replayed_status, replayed_body) = complete(&emulator, &group, hook, &instance);
            assert_eq!(
                replayed_status, 400,
                "case {case:?}: the replayed callback for {hook:?} must be refused, got \
                 {replayed_status} with {replayed_body}"
            );
            let (code, message) = refusal_of(&replayed_body);
            assert_eq!(
                code, VALIDATION_ERROR,
                "case {case:?}: the replayed callback for {hook:?} must be refused \
                 {VALIDATION_ERROR:?}, got {code:?} with {message:?}"
            );
            if last {
                // Nothing of the group holds that instance any more, so the hook is no longer
                // the half of the address that matched nothing: the sentence names the instance
                // alone.
                assert_eq!(
                    message,
                    no_action_at_all_sentence(&instance),
                    "case {case:?}: the replayed callback for the last hook {hook:?} must name \
                     the instance it sent"
                );
            } else {
                assert_eq!(
                    message,
                    no_active_action_sentence(&instance, hook),
                    "case {case:?}: the replayed callback for {hook:?} must name the instance it \
                     sent and the hook it looked under"
                );
                // Still held, and still held however often the group is read: the hooks that
                // have not called back are what hold it.
                for look in 0..STEADY_LOOKS {
                    let seen = reported(&emulator, case, &group);
                    assert_eq!(
                        seen.state_of(&instance),
                        Some(PENDING_WAIT),
                        "case {case:?}, look {look}: {instance} must stay {PENDING_WAIT:?} while \
                         an action of another hook is outstanding, got {:?}",
                        seen.members
                    );
                    std::thread::sleep(LOOK_INTERVAL);
                }
            }
        }

        // ---- and the admission the last callback makes, of that same instance ----
        let admitted = poll_until_members(&emulator, case, &group, IN_SERVICE, 1);
        assert_eq!(
            admitted,
            vec![instance.clone()],
            "case {case:?}: the last callback must admit the instance it was held for, not a \
             replacement"
        );
        let state = ec2_instance_state(&emulator, case, &instance);
        assert_eq!(
            state, EC2_RUNNING,
            "case {case:?}: Amazon EC2 must report the admitted member {instance} \
             {EC2_RUNNING:?}, got {state:?}"
        );
    }
}

/// RULES 1 and 2, the part a client LEANS ON for as long as it watches: a group nothing is
/// asking to move STANDS STILL — the launch a hook still holds goes on being held, and the
/// group a refused capacity left alone goes on reporting the capacity and the members it held —
/// over a long re-read loop rather than over one look.
///
/// A loop of LOOKS, not a measurement of time: each look reads both groups again and asserts
/// what they report, so a member the emulator moves on its own — a hold its own clock released,
/// a member a health check replaced, a launch a refused call half carried out — fails the test
/// at the look that saw it. The two shapes are watched together so one loop covers both rules.
#[test]
fn a_group_nothing_is_asking_to_move_stands_still() {
    let emulator = Started::start();
    let subnets = default_vpc_subnets(&emulator);
    assert!(
        subnets.len() >= 2,
        "the account's default VPC must publish two subnets to place a group over, got \
         {subnets:?}"
    );
    let image = published_image_id(&emulator);
    ec2(
        &emulator,
        "setup",
        "CreateLaunchTemplate",
        &[
            ("LaunchTemplateName", TEMPLATE),
            ("LaunchTemplateData.ImageId", &image),
            ("LaunchTemplateData.InstanceType", INSTANCE_TYPE),
        ],
    );
    let placement = subnets[..2].join(",");
    let case = "a group nothing is asking to move";

    // The held launch: two hooks hold it and one of the two callbacks has come back, so the
    // outstanding action of the other is all that is keeping the instance in its wait state.
    let held_group = "emu-started-asg-steady-held";
    create_group(&emulator, case, held_group, &placement, 0, 1, 0);
    put_launching_hook(&emulator, case, held_group, "hook-a");
    put_launching_hook(&emulator, case, held_group, "hook-b");
    autoscaling(
        &emulator,
        case,
        "SetDesiredCapacity",
        &[
            ("AutoScalingGroupName", held_group),
            ("DesiredCapacity", "1"),
            ("HonorCooldown", "false"),
        ],
    );
    let held = poll_until_members(&emulator, case, held_group, PENDING_WAIT, 1);
    let held_instance = held
        .first()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: one held member must be reported"));
    let (status, body) = complete(&emulator, held_group, "hook-a", &held_instance);
    assert_eq!(
        status, 200,
        "case {case:?}: the first callback must be served, got {status} with {body}"
    );

    // The settled group: one member in service, with a refused capacity change behind it.
    let settled_group = "emu-started-asg-steady-settled";
    create_group(&emulator, case, settled_group, &placement, 0, 2, 1);
    let settled = poll_until_members(&emulator, case, settled_group, IN_SERVICE, 1);
    let settled_ids: BTreeSet<String> = settled.iter().cloned().collect();
    let (refused, refusal) = emulator.form_call(
        "autoscaling",
        "2011-01-01",
        "SetDesiredCapacity",
        &[
            ("AutoScalingGroupName", settled_group),
            ("DesiredCapacity", "5"),
            ("HonorCooldown", "false"),
        ],
    );
    assert_eq!(
        refused, 400,
        "case {case:?}: a capacity above the maximum must be refused, got {refused} with \
         {refusal}"
    );

    for look in 0..WATCHED_LOOKS {
        let waiting = reported(&emulator, case, held_group);
        assert_eq!(
            waiting.state_of(&held_instance),
            Some(PENDING_WAIT),
            "case {case:?}, look {look}: {held_instance} must go on being held at \
             {PENDING_WAIT:?} while the other hook's action is outstanding, got {:?}",
            waiting.members
        );
        let standing = reported(&emulator, case, settled_group);
        assert_eq!(
            standing.capacity, "1",
            "case {case:?}, look {look}: the group must go on holding the capacity it held, got \
             {:?} with the members {:?}",
            standing.capacity, standing.members
        );
        assert_eq!(
            standing.ids(),
            settled_ids,
            "case {case:?}, look {look}: the group must go on holding the members it held, got \
             {:?}",
            standing.members
        );
        std::thread::sleep(WATCH_INTERVAL);
    }

    // And the hold is still a hold: the outstanding callback admits that same instance.
    let (status, body) = complete(&emulator, held_group, "hook-b", &held_instance);
    assert_eq!(
        status, 200,
        "case {case:?}: the last callback must be served, got {status} with {body}"
    );
    let admitted = poll_until_members(&emulator, case, held_group, IN_SERVICE, 1);
    assert_eq!(
        admitted,
        vec![held_instance.clone()],
        "case {case:?}: the last callback must admit the instance that was held"
    );
}

/// One row of rule 2: the bounds the group is configured with, the capacity it is created at,
/// the capacity the refused call asks for and the bound it crosses, and the capacity the
/// group is then asked for inside its bounds.
struct BoundRow {
    case: &'static str,
    min: i32,
    max: i32,
    created: i32,
    requested: i32,
    /// How the sentence names the bound the request crossed, and the bound's own value.
    relation: &'static str,
    bound: i32,
    /// The capacity asked for after the refusal, which the bounds DO admit, and the members
    /// the group then holds.
    admitted: i32,
}

/// RULE 2: on the emulator a client starts, a group created inside its bounds converges to the
/// capacity it was created with, a capacity outside those bounds is refused and moves nothing,
/// and a capacity inside them launches the shortfall while keeping the members already there.
#[test]
fn a_capacity_outside_the_bounds_is_refused_and_moves_nothing() {
    let emulator = Started::start();
    let subnets = default_vpc_subnets(&emulator);
    assert!(
        subnets.len() >= 2,
        "the account's default VPC must publish two subnets to place a group over, got \
         {subnets:?}"
    );
    let image = published_image_id(&emulator);
    ec2(
        &emulator,
        "setup",
        "CreateLaunchTemplate",
        &[
            ("LaunchTemplateName", TEMPLATE),
            ("LaunchTemplateData.ImageId", &image),
            ("LaunchTemplateData.InstanceType", INSTANCE_TYPE),
        ],
    );

    let rows = [
        BoundRow {
            case: "one past a maximum of two",
            min: 0,
            max: 2,
            created: 1,
            requested: 3,
            relation: "above max",
            bound: 2,
            admitted: 2,
        },
        BoundRow {
            case: "far past a maximum of two",
            min: 0,
            max: 2,
            created: 1,
            requested: 5,
            relation: "above max",
            bound: 2,
            admitted: 2,
        },
        BoundRow {
            case: "below a minimum of one",
            min: 1,
            max: 3,
            created: 1,
            requested: 0,
            relation: "below min",
            bound: 1,
            admitted: 3,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let group = format!("emu-started-asg-bounds-{index}");
        let placement = subnets[..2].join(",");
        create_group(
            &emulator,
            case,
            &group,
            &placement,
            row.min,
            row.max,
            row.created,
        );
        let created = usize::try_from(row.created).expect("a small positive capacity");
        let before = poll_until_members(&emulator, case, &group, IN_SERVICE, created);

        // ---- the capacity the bounds do not admit ----
        let (status, body) = emulator.form_call(
            "autoscaling",
            "2011-01-01",
            "SetDesiredCapacity",
            &[
                ("AutoScalingGroupName", &group),
                ("DesiredCapacity", &row.requested.to_string()),
                ("HonorCooldown", "false"),
            ],
        );
        assert_eq!(
            status, 400,
            "case {case:?}: a capacity of {} must be refused, got {status} with {body}",
            row.requested
        );
        let (code, message) = refusal_of(&body);
        assert_eq!(
            code, VALIDATION_ERROR,
            "case {case:?}: the refusal must be {VALIDATION_ERROR:?}, got {code:?} with \
             {message:?}"
        );
        assert_eq!(
            message,
            capacity_bound_sentence(row.requested, row.relation, row.bound),
            "case {case:?}: the refusal must name the capacity asked for and the bound it \
             crossed"
        );

        // ---- which moved nothing, however often the group is read ----
        let expected_capacity = row.created.to_string();
        let expected_ids: BTreeSet<String> = before.iter().cloned().collect();
        for look in 0..STEADY_LOOKS {
            let seen = reported(&emulator, case, &group);
            assert_eq!(
                seen.capacity, expected_capacity,
                "case {case:?}, look {look}: a refused capacity leaves the capacity the group \
                 held, got {:?} with the members {:?}",
                seen.capacity, seen.members
            );
            assert_eq!(
                seen.ids(),
                expected_ids,
                "case {case:?}, look {look}: a refused capacity leaves the members the group \
                 held, got {:?}",
                seen.members
            );
            std::thread::sleep(LOOK_INTERVAL);
        }

        // ---- and the capacity they do admit, which launches the shortfall ----
        autoscaling(
            &emulator,
            case,
            "SetDesiredCapacity",
            &[
                ("AutoScalingGroupName", &group),
                ("DesiredCapacity", &row.admitted.to_string()),
                ("HonorCooldown", "false"),
            ],
        );
        let admitted = usize::try_from(row.admitted).expect("a small positive capacity");
        let settled = poll_until_members(&emulator, case, &group, IN_SERVICE, admitted);
        let settled_ids: BTreeSet<String> = settled.iter().cloned().collect();
        assert!(
            expected_ids.is_subset(&settled_ids),
            "case {case:?}: the members the group already held must still be there, got \
             {settled_ids:?} against {expected_ids:?}"
        );
        for id in &settled {
            let state = ec2_instance_state(&emulator, case, id);
            assert_eq!(
                state, EC2_RUNNING,
                "case {case:?}: Amazon EC2 must report the member {id} {EC2_RUNNING:?}, got \
                 {state:?}"
            );
        }
    }
}

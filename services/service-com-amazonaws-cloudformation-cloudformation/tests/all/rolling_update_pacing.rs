// SPDX-License-Identifier: CC0-1.0

//! The PACE of the batched replacement an `UpdatePolicy`'s `AutoScalingRollingUpdate` asks an
//! update for: how long the operation it holds open takes, and what a client reading the group
//! while it runs can see.
//!
//! RULE: **a batched replacement of an Auto Scaling group's instances is paced over ONE bounded
//! window its batches share, not a span of its own per batch: each batch is held below the
//! group's capacity long enough for a client watching the group to read the dip — never below
//! `MinInstancesInService`, never above the capacity the group holds — and the operation as a
//! whole reaches a terminal stack status inside the wait a client gives a deploy, however many
//! instances the group holds.** CloudFormation "doesn't proceed with a stack creation or update
//! until resources receive the required number of signals", and what a client DOES with the
//! update it started is wait for it: a deployment gate, a canary or a waiter blocks on
//! `DescribeStacks` reporting a terminal `UPDATE_*` status. Nothing the policy promises — the
//! floor under each dip, the ceiling the group never surges past, the rollback a replacement
//! that reported its own bootstrap failed earns — can be read off a stack that has not settled,
//! so a pace which outlasts that wait leaves every reader with no observation at all.
//!
//! Why a client cares: `AutoScalingRollingUpdate` exists so a fleet is replaced a bounded piece
//! at a time and a bad revision is caught at the first batch. A client gets neither outcome from
//! an update that never settles — it cannot tell whether its fleet was replaced, whether the
//! floor held, or whether the failed signal rolled it back — so every behaviour that can only be
//! shown by COMPLETING a paced update stays unexercised.
//!
//! The first suite drives the model of the pacing over a clock of its own, with rows spanning
//! what the rule generalises over: how many instances the group holds, how many of them one
//! batch takes (one, several, and more than the group has), and how many the floor keeps in
//! service (none, some, and all of them — which makes the group borrow capacity before any batch
//! can start). The second drives the whole flow end to end over the wire — create, a paced
//! update, and the update whose replacement reports its bootstrap failed — reading the group
//! through the service that owns it while the stack reports the update in flight.

use std::collections::BTreeSet;
use std::time::{Duration, Instant, SystemTime};

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cloudformation_cloudformation::state::rolling_update::{
    BatchStep, GroupReport, RecordedSignals, RollingUpdate, RollingUpdatePolicy,
    BATCH_REPLACEMENT, MIN_BATCH_REPLACEMENT, PACED_REPLACEMENT_WINDOW,
};

use crate::stack_lifecycle::{
    autoscaling, call, create_stack, ec2, member, router, xml_blocks, xml_text, xml_texts,
};

/// The type the policy governs, and the lifecycle state a serving instance of one is reported in
/// ("`InService` — the instance is running and in service", `Instance$LifecycleState`).
const GROUP_TYPE: &str = "AWS::AutoScaling::AutoScalingGroup";
const IN_SERVICE: &str = "InService";

// ---------------------------------------------------------------------------
// The pacing itself, over a clock of this suite's own
// ---------------------------------------------------------------------------

/// How often the simulated client LOOKS at the group: the interval the simulation below advances
/// its own clock by while the replacement holds, so what each assertion counts is looks rather
/// than anything this test waits for. Nothing here sleeps.
const LOOK: Duration = Duration::from_millis(250);

/// A ceiling on the looks one row's replacement may take, so a model that never came through
/// fails the case instead of running for ever.
const MAX_LOOKS: usize = 10_000;

/// One row: a group whose instances the policy replaces.
struct Row {
    case: &'static str,
    /// How many instances the group holds, which is also the `DesiredCapacity` it was declared
    /// with.
    instances: usize,
    /// `MaxSize`: the ceiling on what a replacement that must launch before it terminates may
    /// borrow.
    max_size: usize,
    /// `MaxBatchSize` and `MinInstancesInService`, as the policy states them.
    max_batch_size: usize,
    min_instances_in_service: usize,
    /// The fewest instances a client watching the group must see it serving, which is the dip the
    /// policy's floor is a floor under.
    floor: usize,
    /// The most it may see it serving: the capacity the group holds while the replacement runs —
    /// the capacity it was declared with, plus whatever a floor that leaves nothing to spare
    /// makes it borrow.
    ceiling: usize,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "three instances replaced one at a time, with one kept in service",
            instances: 3,
            max_size: 4,
            max_batch_size: 1,
            min_instances_in_service: 1,
            floor: 2,
            ceiling: 3,
        },
        Row {
            case: "four instances replaced two at a time",
            instances: 4,
            max_size: 6,
            max_batch_size: 2,
            min_instances_in_service: 2,
            floor: 2,
            ceiling: 4,
        },
        Row {
            case: "six instances replaced one at a time with no floor at all",
            instances: 6,
            max_size: 8,
            max_batch_size: 1,
            min_instances_in_service: 0,
            floor: 5,
            ceiling: 6,
        },
        Row {
            case: "a batch larger than the group, so one batch takes all of it",
            instances: 2,
            max_size: 4,
            max_batch_size: 3,
            min_instances_in_service: 0,
            floor: 0,
            ceiling: 2,
        },
        Row {
            case: "a floor that keeps every instance in service, so the group borrows capacity \
                   first",
            instances: 2,
            max_size: 3,
            max_batch_size: 1,
            min_instances_in_service: 2,
            floor: 2,
            ceiling: 3,
        },
        Row {
            case: "a group of one",
            instances: 1,
            max_size: 2,
            max_batch_size: 1,
            min_instances_in_service: 0,
            floor: 0,
            ceiling: 1,
        },
    ]
}

/// The group the simulation holds, as the owning service would report it.
struct Group {
    in_service: Vec<String>,
    desired_capacity: usize,
    max_size: usize,
    launched: usize,
}

impl Group {
    /// Converge on the capacity the group is configured for, which is what it does with every
    /// capacity it is given: it launches replacements until it holds that many, each of which
    /// SIGNALS as its boot configuration asks, or terminates what it holds above it.
    fn converge(&mut self, signals: &mut RecordedSignals) {
        while self.in_service.len() < self.desired_capacity {
            self.launched += 1;
            let instance_id = format!("i-after-{}", self.launched);
            signals.succeeded.insert(instance_id.clone());
            self.in_service.push(instance_id);
        }
        while self.in_service.len() > self.desired_capacity {
            self.in_service.pop();
        }
    }

    /// What a `DescribeAutoScalingGroups` answer about the group says.
    fn report(&self) -> GroupReport {
        GroupReport {
            desired_capacity: self.desired_capacity,
            max_size: self.max_size,
            instances: self
                .in_service
                .iter()
                .map(|instance_id| (instance_id.clone(), IN_SERVICE.to_string()))
                .collect(),
        }
    }
}

/// What a client looking at the group every [`LOOK`] saw of one replacement, and what the
/// replacement cost on the clock.
struct Observed {
    floor: usize,
    ceiling: usize,
    /// How many looks found the group serving fewer instances than it HOLDS while the
    /// replacement runs: the dips the policy makes readable.
    dipped_looks: usize,
    /// How many batches the replacement took its instances out of service in.
    batches: usize,
    /// How long the whole replacement took on the simulation's own clock.
    elapsed: Duration,
    /// The instances the group holds once it is through.
    settled: Vec<String>,
}

/// Carry one row's replacement through, step by step, over a clock this function advances
/// itself: the step is the model's ([`RollingUpdate::next_step`]) and what each step does to the
/// group is what the owning service does with it.
fn replace(row: &Row) -> Observed {
    let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1_767_225_600);
    let mut now = start;
    let original: Vec<String> = (0..row.instances)
        .map(|index| format!("i-before-{index}"))
        .collect();
    let mut plan = RollingUpdate {
        logical_id: "Group".to_string(),
        resource_type: GROUP_TYPE.to_string(),
        physical_resource_id: "paced-group".to_string(),
        policy: RollingUpdatePolicy {
            max_batch_size: row.max_batch_size,
            min_instances_in_service: row.min_instances_in_service,
            min_successful_instances_percent: 100,
            // The span the policy documents for a batch that waits on signals, which no row
            // reaches: every row's replacements signal.
            pause_time: Duration::from_secs(300),
            wait_on_resource_signals: true,
        },
        original: original.iter().cloned().collect(),
        batch: Vec::new(),
        batch_started_at: now,
        desired: row.instances,
        started: true,
        finished: false,
    };
    let mut group = Group {
        in_service: original,
        desired_capacity: row.instances,
        max_size: row.max_size,
        launched: 0,
    };
    let mut signals = RecordedSignals::default();
    let mut launch_withheld = false;
    let (mut floor, mut ceiling, mut dipped_looks, mut batches) = (row.instances, 0usize, 0, 0);
    for _ in 0..MAX_LOOKS {
        let serving = group.in_service.len();
        floor = floor.min(serving);
        ceiling = ceiling.max(serving);
        if serving < row.ceiling {
            dipped_looks += 1;
        }
        match plan.next_step(&group.report(), &signals, launch_withheld, now) {
            // Nothing is owed at this instant: the client looks again, which is the only thing
            // that moves this simulation's clock.
            BatchStep::Hold => now += LOOK,
            BatchStep::Replace(batch) => {
                // The group's launches are held back BEFORE the batch is terminated, so its
                // instances leave service before their replacements are launched.
                launch_withheld = true;
                group.in_service.retain(|held| !batch.contains(held));
                plan.batch = batch;
                plan.batch_started_at = now;
                batches += 1;
            }
            BatchStep::LaunchReplacements(capacity) => {
                launch_withheld = false;
                group.desired_capacity = capacity;
                group.converge(&mut signals);
            }
            BatchStep::Grow(capacity) | BatchStep::Shrink(capacity) => {
                group.desired_capacity = capacity;
                group.converge(&mut signals);
            }
            BatchStep::Finished => {
                return Observed {
                    floor,
                    ceiling,
                    dipped_looks,
                    batches,
                    elapsed: now
                        .duration_since(start)
                        .expect("a clock this function advanced itself"),
                    settled: group.in_service,
                };
            }
            BatchStep::Failed(reason) => panic!(
                "case {:?}: expected the replacement to come through, got Failed({reason:?})",
                row.case
            ),
        }
    }
    panic!(
        "case {:?}: the replacement did not come through within {MAX_LOOKS} looks",
        row.case
    );
}

/// RULE: the batches of one replacement SHARE one bounded window — so the whole operation is
/// over inside the wait a client gives a deploy — and each batch's dip lasts long enough to be
/// read, under the group's capacity and above the policy's floor.
#[test]
fn a_replacement_is_paced_over_one_bounded_window_its_batches_share() {
    for row in rows() {
        let case = row.case;
        let batches = row.instances.div_ceil(row.max_batch_size).max(1);
        let divisor = u32::try_from(batches).expect("a group of a readable size");
        // What one batch is held for: the window the whole replacement is paced over, shared
        // between its batches, between the floor and the ceiling one hold has.
        let hold = (PACED_REPLACEMENT_WINDOW / divisor)
            .clamp(MIN_BATCH_REPLACEMENT, BATCH_REPLACEMENT);
        let observed = replace(&row);

        assert_eq!(
            observed.batches, batches,
            "case {case:?}: expected {} instance(s) taken {} at a time to be replaced in \
             {batches} batch(es), got {}",
            row.instances, row.max_batch_size, observed.batches
        );
        // The whole replacement: one hold per batch, and the client's last look on top of it.
        let paced_over = hold * divisor;
        assert!(
            observed.elapsed <= paced_over + LOOK,
            "case {case:?}: expected the replacement to be paced over {paced_over:?} — \
             {batches} batch(es) sharing {PACED_REPLACEMENT_WINDOW:?} — got {:?}",
            observed.elapsed
        );
        // ...and that window is the bound the rule states: the budget the batches share, or the
        // floor under one batch's hold where there are more batches than shares of it.
        let bound = PACED_REPLACEMENT_WINDOW.max(MIN_BATCH_REPLACEMENT * divisor);
        assert!(
            observed.elapsed <= bound,
            "case {case:?}: expected the whole replacement to be over inside {bound:?}, got {:?}",
            observed.elapsed
        );

        // Each batch was READABLE: every look of a client watching the group found it below the
        // capacity it was declared with for as long as the hold lasted.
        let looks_per_dip = hold.as_millis() / LOOK.as_millis();
        let readable = usize::try_from(looks_per_dip * u128::from(divisor))
            .expect("a count of looks");
        assert!(
            observed.dipped_looks >= readable,
            "case {case:?}: expected at least {readable} look(s) to find the group serving \
             fewer than the {} instances it holds — {looks_per_dip} per batch — got {}",
            row.ceiling,
            observed.dipped_looks
        );
        assert_eq!(
            (observed.floor, observed.ceiling),
            (row.floor, row.ceiling),
            "case {case:?}: expected the group to be seen serving between {} and {} instances \
             under a floor of {} and a MaxBatchSize of {}, got {} to {}",
            row.floor,
            row.ceiling,
            row.min_instances_in_service,
            row.max_batch_size,
            observed.floor,
            observed.ceiling
        );
        assert!(
            observed.floor >= row.min_instances_in_service,
            "case {case:?}: expected the group never to be seen below its floor of {}, got {}",
            row.min_instances_in_service,
            observed.floor
        );

        // ...and every instance the replacement found was replaced: the group holds the capacity
        // it was declared with, out of instances it launched since.
        assert_eq!(
            observed.settled.len(),
            row.instances,
            "case {case:?}: expected the group to settle at {} instance(s), got {:?}",
            row.instances,
            observed.settled
        );
        let left_behind: Vec<&String> = observed
            .settled
            .iter()
            .filter(|held| held.starts_with("i-before-"))
            .collect();
        assert!(
            left_behind.is_empty(),
            "case {case:?}: expected every instance of the earlier configuration to be \
             replaced, got {left_behind:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// The whole flow, end to end over the wire
// ---------------------------------------------------------------------------

/// The AMI the group's instances launch from, in Amazon EC2's own id form, and a published
/// instance type.
const IMAGE_ID: &str = "ami-00000000000000001";
const INSTANCE_TYPE: &str = "t3.micro";

/// The group's declared capacity, the batch size its policy states and the floor it keeps.
const DESIRED_CAPACITY: usize = 3;
const MAX_BATCH_SIZE: usize = 1;
const MIN_INSTANCES_IN_SERVICE: usize = 1;

/// How long one leg of the flow is given to reach a terminal stack status.
///
/// Twice the window the whole replacement is paced over, plus room for the stack's own
/// transitions and the calls each batch makes on a loaded host — so what the case holds the
/// emulator to is the BOUND the rule states (the operation settles inside the wait a client gives
/// a deploy) with generous room inside it, and the condition each leg waits for is the status
/// rather than the time it took.
const LEG_WINDOW: Duration =
    Duration::from_secs(PACED_REPLACEMENT_WINDOW.as_secs() * 2 + 10);

/// How often the client of this suite LOOKS at the group and at the stack while the update runs:
/// the cadence a deployment gate reads them on, which is seconds rather than milliseconds.
const CLIENT_LOOK_INTERVAL: Duration = Duration::from_secs(1);

/// The boot configuration of the group's instances: it reports the outcome of its own bootstrap
/// with the helper script's exit code — "a non-zero exit code" is the failure of that bootstrap —
/// and carries the generation it belongs to, which is what makes one revision's configuration
/// differ from another's.
fn boot_configuration(generation: u32, exit_code: &str) -> String {
    format!(
        "#!/bin/bash\n# generation {generation}\n# signal={exit_code}\n/opt/aws/bin/cfn-signal \
         -e {exit_code} --stack rolling-update-pacing --resource Group --region us-east-1\n"
    )
}

/// The estate the flow deploys: the launch template the group boots from, and the group whose
/// `CreationPolicy` its instances' signals release and whose `UpdatePolicy` paces an update of
/// it.
fn estate(generation: u32, exit_code: &str) -> String {
    json!({"Resources": {
        "Launch": {
            "Type": "AWS::EC2::LaunchTemplate",
            "Properties": {"LaunchTemplateData": {
                "ImageId": IMAGE_ID,
                "InstanceType": INSTANCE_TYPE,
                "UserData": {"Fn::Base64": boot_configuration(generation, exit_code)},
            }},
        },
        "Group": {
            "Type": "AWS::AutoScaling::AutoScalingGroup",
            "Properties": {
                "MinSize": "1",
                "MaxSize": "4",
                "DesiredCapacity": DESIRED_CAPACITY.to_string(),
                "AvailabilityZones": ["us-east-1a"],
                "LaunchTemplate": {
                    "LaunchTemplateId": {"Ref": "Launch"},
                    "Version": {"Fn::GetAtt": ["Launch", "LatestVersionNumber"]},
                },
            },
            "CreationPolicy": {"ResourceSignal": {
                "Count": DESIRED_CAPACITY,
                "Timeout": "PT15M",
            }},
            "UpdatePolicy": {"AutoScalingRollingUpdate": {
                "MaxBatchSize": MAX_BATCH_SIZE,
                "MinInstancesInService": MIN_INSTANCES_IN_SERVICE,
                "MinSuccessfulInstancesPercent": 100,
                "WaitOnResourceSignals": true,
            }},
        },
    }})
    .to_string()
}

/// The `StackStatus` the stack reports right now.
async fn stack_status(case: &str, router: &MultiServiceRouter, stack: &str) -> String {
    let (code, body) = call(router, "DescribeStacks", &[member("StackName", stack)]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected DescribeStacks({stack}) to answer, got {code} {body}"
    );
    xml_text(&body, "StackStatus").unwrap_or_default()
}

/// Poll the stack the way a client's waiter does and answer the status it SETTLED in, failing the
/// case when it is still in flight after [`LEG_WINDOW`].
async fn settled_within(case: &str, router: &MultiServiceRouter, stack: &str) -> String {
    let deadline = Instant::now() + LEG_WINDOW;
    loop {
        let status = stack_status(case, router, stack).await;
        if !status.ends_with("_IN_PROGRESS") {
            return status;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the operation to reach a terminal status within \
             {LEG_WINDOW:?}, got {status:?}; events {:?}",
            event_trail(router, stack).await
        );
        tokio::time::sleep(CLIENT_LOOK_INTERVAL).await;
    }
}

/// The ids the group's owning service reports IN SERVICE in it, sorted.
async fn in_service(case: &str, router: &MultiServiceRouter, group: &str) -> Vec<String> {
    let body = described(case, router, group).await;
    let mut serving: Vec<String> = xml_texts(&body, "InstanceId")
        .into_iter()
        .zip(xml_texts(&body, "LifecycleState"))
        .filter(|(_, state)| state == IN_SERVICE)
        .map(|(instance_id, _)| instance_id)
        .collect();
    serving.sort();
    serving
}

/// The launch template version the GROUP itself launches from, read off its own
/// `LaunchTemplate` — the first one the answer carries, the group's own, ahead of the
/// specification each instance reports.
async fn group_launch_template_version(
    case: &str,
    router: &MultiServiceRouter,
    group: &str,
) -> String {
    let body = described(case, router, group).await;
    xml_blocks(&body, "LaunchTemplate")
        .first()
        .and_then(|specification| xml_text(specification, "Version"))
        .unwrap_or_else(|| {
            panic!("case {case:?}: the group reports no launch template version: {body}")
        })
}

/// One `DescribeAutoScalingGroups` answer about `group`.
async fn described(case: &str, router: &MultiServiceRouter, group: &str) -> String {
    let (code, body) = autoscaling(
        router,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", group)],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected Amazon EC2 Auto Scaling to describe {group}, got {code} {body}"
    );
    body
}

/// The physical id the stack reports for one of its resources.
async fn physical_id(case: &str, router: &MultiServiceRouter, stack: &str, logical: &str) -> String {
    let (code, body) = call(
        router,
        "DescribeStackResource",
        &[
            member("StackName", stack),
            member("LogicalResourceId", logical),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected DescribeStackResource({logical}) to answer, got {code} {body}"
    );
    xml_text(&body, "PhysicalResourceId").unwrap_or_default()
}

/// The boot configuration Amazon EC2 holds in one version of a launch template, decoded.
async fn version_boot_configuration(
    case: &str,
    router: &MultiServiceRouter,
    launch_template: &str,
    version: &str,
) -> String {
    let (code, body) = ec2(
        router,
        "DescribeLaunchTemplateVersions",
        &[("LaunchTemplateId", launch_template), ("Versions.1", version)],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected Amazon EC2 to describe version {version}, got {code} {body}"
    );
    let encoded = xml_text(&body, "userData").unwrap_or_else(|| {
        panic!("case {case:?}: version {version} carries no boot configuration: {body}")
    });
    let decoded = ::aws_smithy_types::base64::decode(&encoded)
        .unwrap_or_else(|_| panic!("case {case:?}: version {version} carries {encoded:?}"));
    String::from_utf8(decoded)
        .unwrap_or_else(|_| panic!("case {case:?}: version {version} carries {encoded:?}"))
}

/// The state Amazon EC2 reports one instance in.
async fn instance_state(case: &str, router: &MultiServiceRouter, instance_id: &str) -> String {
    let (code, body) = ec2(router, "DescribeInstances", &[("InstanceId.1", instance_id)]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected DescribeInstances({instance_id}) to answer, got {code} {body}"
    );
    // Read inside the instance's own `instanceState`, since `name` is an element many members
    // carry.
    xml_blocks(&body, "instanceState")
        .into_iter()
        .next()
        .and_then(|state| xml_text(&state, "name"))
        .unwrap_or_default()
}

/// Every `logical:status:reason` triple the stack's event stream carries, which is the diagnosis
/// a failing assertion reports.
async fn event_trail(router: &MultiServiceRouter, stack: &str) -> Vec<String> {
    let (_, body) = call(router, "DescribeStackEvents", &[member("StackName", stack)]).await;
    xml_blocks(&body, "member")
        .iter()
        .map(|event| {
            format!(
                "{}:{}:{}",
                xml_text(event, "LogicalResourceId").unwrap_or_default(),
                xml_text(event, "ResourceStatus").unwrap_or_default(),
                xml_text(event, "ResourceStatusReason").unwrap_or_default()
            )
        })
        .collect()
}

/// RULE, end to end: the create completes on the signals the group's own instances send, the
/// paced update is readable while it runs and settles inside a client's wait, and the update
/// whose replacement reports its bootstrap failed is rolled back to the configuration it started
/// from.
#[tokio::test]
async fn a_paced_update_settles_and_a_failed_signal_rolls_it_back() {
    const CASE: &str = "a group whose UpdatePolicy asks for its instances to be replaced";
    let stack = "rolling-update-pacing";
    let router = router();

    // The create: the group's three instances signal their own bootstrap, which is what the
    // `CreationPolicy` waits for.
    let (code, body) = create_stack(&router, stack, &estate(1, "0"), &[]).await;
    assert_eq!(
        code, 200,
        "case {CASE:?}: expected CreateStack to succeed, got {code} {body}"
    );
    let status = settled_within(CASE, &router, stack).await;
    assert_eq!(
        status, "CREATE_COMPLETE",
        "case {CASE:?}: expected the signalled create to complete, got {status:?}; events {:?}",
        event_trail(&router, stack).await
    );
    let group = physical_id(CASE, &router, stack, "Group").await;
    let launch_template = physical_id(CASE, &router, stack, "Launch").await;
    let before = in_service(CASE, &router, &group).await;
    assert_eq!(
        before.len(),
        DESIRED_CAPACITY,
        "case {CASE:?}: expected the group to serve {DESIRED_CAPACITY} instances after the \
         create, got {before:?}"
    );
    let created_version = group_launch_template_version(CASE, &router, &group).await;

    // The update: a changed boot configuration, which is a new launch template version and so a
    // change to the group's own `LaunchTemplate` — the change the policy paces.
    let (code, body) = call(
        &router,
        "UpdateStack",
        &[
            member("StackName", stack),
            member("TemplateBody", &estate(2, "0")),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {CASE:?}: expected UpdateStack to be accepted, got {code} {body}"
    );

    // ...sampled the way a client watching a deploy samples it: the group is read every look
    // while the stack reports the update in flight.
    let deadline = Instant::now() + LEG_WINDOW;
    let mut samples: Vec<usize> = Vec::new();
    let settled = loop {
        samples.push(in_service(CASE, &router, &group).await.len());
        let status = stack_status(CASE, &router, stack).await;
        if !status.ends_with("_IN_PROGRESS") {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "case {CASE:?}: expected the paced update to reach a terminal status within \
             {LEG_WINDOW:?}, got {status:?} after the samples {samples:?}; events {:?}",
            event_trail(&router, stack).await
        );
        tokio::time::sleep(CLIENT_LOOK_INTERVAL).await;
    };
    assert_eq!(
        settled, "UPDATE_COMPLETE",
        "case {CASE:?}: expected the paced update to complete, got {settled:?}; events {:?}",
        event_trail(&router, stack).await
    );

    // What those samples must show: the dip is exactly one batch deep, is never below the floor
    // the policy states, never above the capacity the group was declared with, and was found by
    // more than one look of such a client.
    let floor = samples.iter().copied().min().unwrap_or_default();
    let ceiling = samples.iter().copied().max().unwrap_or_default();
    let dipped = samples
        .iter()
        .filter(|serving| **serving < DESIRED_CAPACITY)
        .count();
    assert_eq!(
        floor,
        DESIRED_CAPACITY - MAX_BATCH_SIZE,
        "case {CASE:?}: expected the group to be seen serving {} instances while a batch was \
         held, got the samples {samples:?}",
        DESIRED_CAPACITY - MAX_BATCH_SIZE
    );
    assert!(
        floor >= MIN_INSTANCES_IN_SERVICE,
        "case {CASE:?}: expected the group never to be seen below its floor of \
         {MIN_INSTANCES_IN_SERVICE}, got the samples {samples:?}"
    );
    assert_eq!(
        ceiling, DESIRED_CAPACITY,
        "case {CASE:?}: expected the group never to be seen above the {DESIRED_CAPACITY} \
         instances it was declared with, got the samples {samples:?}"
    );
    assert!(
        dipped >= DESIRED_CAPACITY / MAX_BATCH_SIZE,
        "case {CASE:?}: expected each of the {} batches to be found held by a look of a client \
         watching the group, got the samples {samples:?}",
        DESIRED_CAPACITY / MAX_BATCH_SIZE
    );

    // ...and the update really replaced the fleet: every instance of the earlier configuration
    // is gone, the group holds the capacity it was declared with, it launches from the new
    // version, and the instances it holds are running at Amazon EC2.
    let after = in_service(CASE, &router, &group).await;
    assert_eq!(
        after.len(),
        DESIRED_CAPACITY,
        "case {CASE:?}: expected the group to serve {DESIRED_CAPACITY} instances after the \
         update, got {after:?}"
    );
    let kept: Vec<&String> = after.iter().filter(|held| before.contains(held)).collect();
    assert!(
        kept.is_empty(),
        "case {CASE:?}: expected every pre-update instance to be replaced, got {kept:?} still \
         serving out of {before:?}"
    );
    let updated_version = group_launch_template_version(CASE, &router, &group).await;
    assert_ne!(
        updated_version, created_version,
        "case {CASE:?}: expected the group to be pinned to the new launch template version, got \
         {updated_version:?} against {created_version:?}"
    );
    for instance_id in &after {
        let state = instance_state(CASE, &router, instance_id).await;
        assert_eq!(
            state, "running",
            "case {CASE:?}: expected Amazon EC2 to report {instance_id} running, got {state:?}"
        );
    }

    // The last leg: a revision whose instances report their own bootstrap FAILED. "A failure
    // signal causes CloudFormation to immediately fail the stack creation or update", so the
    // update is cancelled and rolled back to the configuration it started from.
    let (code, body) = call(
        &router,
        "UpdateStack",
        &[
            member("StackName", stack),
            member("TemplateBody", &estate(3, "1")),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {CASE:?}: expected the failing UpdateStack to be accepted, got {code} {body}"
    );
    let settled = settled_within(CASE, &router, stack).await;
    assert_eq!(
        settled, "UPDATE_ROLLBACK_COMPLETE",
        "case {CASE:?}: expected the failed signal to roll the update back, got {settled:?}; \
         events {:?}",
        event_trail(&router, stack).await
    );

    // The group is back on the version it was updated to before this leg, whose boot
    // configuration is the one that signals success...
    let restored_version = group_launch_template_version(CASE, &router, &group).await;
    assert_eq!(
        restored_version, updated_version,
        "case {CASE:?}: expected the rollback to restore the launch template version the group \
         had, got {restored_version:?} against {updated_version:?}"
    );
    let restored = version_boot_configuration(CASE, &router, &launch_template, &restored_version)
        .await;
    assert!(
        restored.contains("signal=0") && !restored.contains("signal=1"),
        "case {CASE:?}: expected the restored version to carry the boot configuration that \
         signals success, got {restored:?}"
    );
    // ...the group is settled back at the capacity it was declared with...
    let rolled_back = in_service(CASE, &router, &group).await;
    assert_eq!(
        rolled_back.len(),
        DESIRED_CAPACITY,
        "case {CASE:?}: expected the group to settle back at {DESIRED_CAPACITY} instances, got \
         {rolled_back:?}"
    );
    // ...and the stack says WHY on the group itself: an event of the group whose reason names
    // the signal that stopped the update.
    let blamed: BTreeSet<String> = event_trail(&router, stack)
        .await
        .into_iter()
        .filter(|event| event.starts_with("Group:"))
        .filter(|event| event.to_lowercase().contains("signal"))
        .collect();
    assert!(
        !blamed.is_empty(),
        "case {CASE:?}: expected an event of the group to blame the signal, got {:?}",
        event_trail(&router, stack).await
    );
}

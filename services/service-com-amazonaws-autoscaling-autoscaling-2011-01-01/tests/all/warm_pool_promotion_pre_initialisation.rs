// SPDX-License-Identifier: CC0-1.0

//! A warm pool's instances are PRE-INITIALIZED, and the group and Amazon EC2 settle one
//! move together.
//!
//! THE RULE under test: a warm pool holds "a pool of pre-initialized EC2 instances", so the
//! instance the pool prepares has already come up and run its user-data program before the
//! pool puts it in the state it keeps it in — and a `LifecycleState` this service reports is
//! a state Amazon EC2 reports for the same instance, so a member the group reports
//! `InService` is an instance Amazon EC2 reports `running` on a machine whose operating
//! system has come up. The two halves are one rule: the Amazon EC2 record of a move this
//! service decides settles on the span THIS service settles that move on, and the moves
//! Amazon EC2 already owed the instance are applied before the next one lands on it.
//!
//! What follows from it, and is what a client reads a promoted instance to learn: the
//! initialisation on the instance's storage was done in an EARLIER boot than the one now
//! serving, which is the evidence that the instance was prepared before the scale-out asked
//! for it.
//!
//! The rows differ along what the rule generalises over: every published `WarmPoolState`
//! (`smithy_query(query="shape",shape="WarmPoolState")`), hence whether the pool keeps its
//! instance stopped (so the serving boot is a LATER boot) or running (so the boot it was
//! initialised in is the one serving), and which request raises the capacity that consumes
//! it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_autoscaling_autoscaling_2011_01_01 as autoscaling;
use service_com_amazonaws_ec2_amazonec2::state as ec2;

use crate::support::{
    borrowed, ec2_query, emulator, list_members, p, query, seed_subnets, tag_value, tag_values,
    SEEDED_IMAGE_ID, SEEDED_INSTANCE_TYPE,
};

/// How often a poll re-reads the state it is waiting on.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// How long a poll keeps trying before it gives up: the lifecycle span this service owes a
/// transition and the one Amazon EC2 owes, with ample margin for a loaded test machine.
/// Derived from the services' own spans rather than written out, so they cannot drift apart.
fn poll_budget() -> Duration {
    autoscaling::state::LIFECYCLE_TRANSITION.max(ec2::TRANSITION_DELAY) + Duration::from_secs(10)
}

/// The `LifecycleState` of an instance that has reached service, from the model's own
/// `LifecycleState` enum (`smithy_query(query="shape",shape="LifecycleState")`).
const IN_SERVICE: &str = "InService";

/// The file the instance's own user-data program stamps its initialisation in, which is how
/// a client learns from INSIDE the machine when its filesystem was first initialised.
const MARKER_PATH: &str = "/var/tmp/warm-pool-initialised";

/// The path a Linux guest publishes the identity of the RUNNING boot at, which is what tells
/// one boot of a machine from another.
const BOOT_ID_PATH: &str = "/proc/sys/kernel/random/boot_id";

/// The program the instance's user data gives its guest: a user-data SCRIPT, which cloud-init
/// runs once per instance, so the line it appends is the stamp of the boot that INITIALISED
/// the machine — the epoch its clock read then, and the identity of that boot.
fn init_program() -> String {
    format!("#!/bin/sh\necho \"$(date +%s) $(cat {BOOT_ID_PATH})\" >> {MARKER_PATH}\n")
}

/// The script the probe runs in the promoted guest: what the machine's storage says about its
/// initialisation, which boot is serving now, and what its clock reads.
fn probe_script() -> String {
    format!(
        "echo \"init=$(head -n 1 {MARKER_PATH})\"\necho \"boot=$(cat {BOOT_ID_PATH})\"\necho \
         \"now=$(date +%s)\""
    )
}

/// One row of the table.
struct Row {
    case: &'static str,
    /// The `PoolState` the pool is put in, one of the model's own `WarmPoolState` values.
    pool_state: &'static str,
    /// The `InstanceStateName` Amazon EC2 reports while the pool holds the instance: only
    /// `Running` leaves it running, the other two published states being states an instance
    /// is stopped in.
    pooled_ec2_state: &'static str,
    /// The request that raises the group's capacity, which is what consumes the pool.
    raise_with: &'static str,
    /// Whether the boot now serving is a LATER boot than the one that initialised the
    /// machine: a pool that stopped its instance starts it again, a pool that kept it
    /// running never did.
    serves_a_later_boot: bool,
}

/// Every row: the pool prepares an instance that has already initialised itself, the raise
/// takes that same instance into service, Amazon EC2 reports it running on the first read
/// after the group reports it in service, its guest answers a program at once, and what the
/// probe reads of the machine's own storage is the initialisation of the expected boot.
#[tokio::test]
async fn a_promoted_warm_pool_instance_was_initialised_in_an_earlier_boot() {
    let rows = [
        Row {
            case: "a stopped pool, raised with SetDesiredCapacity",
            pool_state: "Stopped",
            pooled_ec2_state: "stopped",
            raise_with: "SetDesiredCapacity",
            serves_a_later_boot: true,
        },
        Row {
            case: "a hibernated pool, raised through the group's update",
            pool_state: "Hibernated",
            pooled_ec2_state: "stopped",
            raise_with: "UpdateAutoScalingGroup",
            serves_a_later_boot: true,
        },
        Row {
            case: "a running pool, which never stopped its instance",
            pool_state: "Running",
            pooled_ec2_state: "running",
            raise_with: "SetDesiredCapacity",
            serves_a_later_boot: false,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        // One emulator per row: each row is its own account, so the ids of one row never
        // explain another's.
        let (router, engine) = emulator();
        let subnets = seed_subnets(&engine, 1);
        let template = format!("lt-warm-init-{index}");
        create_template_with_user_data(&router, row.case, &template).await;
        let group = format!("asg-warm-init-{index}");
        create_group(&router, row.case, &group, &template, &subnets[0].id).await;

        let put = vec![
            p("AutoScalingGroupName", group.clone()),
            p("PoolState", row.pool_state),
            p("MinSize", "1"),
        ];
        let (status, body) = query(&router, "PutWarmPool", &borrowed(&put)).await;
        assert_eq!(
            status, 200,
            "case {:?}: PutWarmPool expected 200, got {status}: {body}",
            row.case
        );

        // The instance the pool PREPARED, once it is in the pool's own state.
        let prepared = settled_pool(&router, row.case, &group, &format!("Warmed:{}", row.pool_state)).await;
        assert_eq!(
            prepared.len(),
            1,
            "case {:?}: expected the pool to prepare one instance in Warmed:{}, got {prepared:?}",
            row.case,
            row.pool_state
        );
        let pooled = prepared[0].clone();
        let pooled_state = ec2_instance_settled(&router, &pooled, row.pooled_ec2_state).await;
        assert_eq!(
            pooled_state.as_deref(),
            Some(row.pooled_ec2_state),
            "case {:?}: the pooled instance {pooled} must be {} in Amazon EC2, got \
             {pooled_state:?}",
            row.case,
            row.pooled_ec2_state
        );

        // It is PRE-INITIALIZED: its own user-data program has already run, so the stamp of
        // the boot that initialised it is on the machine's storage while it still sits in the
        // pool.
        let prepared_marker = guest_marker(&engine, &pooled).unwrap_or_else(|| {
            panic!(
                "case {:?}: the pooled instance {pooled} must have initialised itself in the \
                 pool, got nothing at {MARKER_PATH}",
                row.case
            )
        });
        let stamp: Vec<&str> = prepared_marker.split_whitespace().collect();
        assert_eq!(
            stamp.len(),
            2,
            "case {:?}: expected one epoch and one boot id stamped at {MARKER_PATH}, got \
             {prepared_marker:?}",
            row.case
        );
        let initialised_in = stamp[1].to_string();

        // The raise CONSUMES that prepared instance.
        let (status, body) = query(
            &router,
            row.raise_with,
            &[
                ("AutoScalingGroupName", group.as_str()),
                ("DesiredCapacity", "1"),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: {} expected 200, got {status}: {body}",
            row.case, row.raise_with
        );
        let in_service = settled_group(&router, row.case, &group).await;
        assert_eq!(
            in_service,
            vec![pooled.clone()],
            "case {:?}: expected the prepared instance {pooled} in service, got {in_service:?}",
            row.case
        );

        // THE RULE: on the FIRST read after the group reports it in service — no waiting at
        // all — Amazon EC2 reports that same instance running.
        let served_state = ec2_instance_state(&router, &pooled).await;
        assert_eq!(
            served_state.as_deref(),
            Some("running"),
            "case {:?}: a member the group reports in service is an instance Amazon EC2 \
             reports running, got {served_state:?} for {pooled}",
            row.case
        );

        // ... and its operating system has come up with it, so the guest answers a program.
        let run = guest_run(&engine, &pooled, &probe_script()).unwrap_or_else(|| {
            panic!(
                "case {:?}: the guest of the promoted instance {pooled} must run a program",
                row.case
            )
        });
        assert_eq!(
            run.status,
            0,
            "case {:?}: expected the probe to succeed, got status {} with errors {:?}",
            row.case,
            run.status,
            run.errors
        );
        assert!(
            run.errors.is_empty(),
            "case {:?}: expected the probe to write no diagnostic, got {:?}",
            row.case,
            run.errors
        );
        let written = run.output.join("\n");
        let init = field(&run.output, "init=");
        let serving_boot = field(&run.output, "boot=");
        let now = field(&run.output, "now=");
        assert_eq!(
            init.as_deref(),
            Some(prepared_marker.trim()),
            "case {:?}: the initialisation the pool performed must still be on the instance's \
             storage, got {written:?}",
            row.case
        );
        let init_epoch: i64 = stamp[0].parse().unwrap_or_else(|_| {
            panic!(
                "case {:?}: expected the epoch the machine's clock read when it initialised, \
                 got {:?}",
                row.case, stamp[0]
            )
        });
        let now_epoch: i64 = now.as_deref().unwrap_or_default().parse().unwrap_or_else(|_| {
            panic!(
                "case {:?}: expected the epoch the machine's clock reads now, got {written:?}",
                row.case
            )
        });
        assert!(
            init_epoch > 0 && init_epoch <= now_epoch,
            "case {:?}: expected the machine to have been initialised no later than the \
             instant it now reads, got {init_epoch} against {now_epoch}",
            row.case
        );
        // And WHICH boot initialised it: a pool that stopped its instance started it again,
        // so the serving boot is a later one; a pool that kept it running is serving on the
        // boot that initialised it.
        let serving_boot = serving_boot.unwrap_or_else(|| {
            panic!(
                "case {:?}: expected the identity of the serving boot, got {written:?}",
                row.case
            )
        });
        assert_eq!(
            serving_boot != initialised_in,
            row.serves_a_later_boot,
            "case {:?}: expected serving a later boot == {}, got initialised in \
             {initialised_in:?} and serving {serving_boot:?}",
            row.case,
            row.serves_a_later_boot
        );
    }
}

/// The value the line starting with `prefix` carries, out of the lines a probe wrote.
fn field(lines: &[String], prefix: &str) -> Option<String> {
    lines
        .iter()
        .find_map(|line| line.strip_prefix(prefix))
        .map(|value| value.trim().to_string())
}

/// Create one Amazon EC2 launch template over that service's own wire, carrying the
/// user-data program every instance launched from it initialises itself with.
///
/// "User data must be base64-encoded" (`RequestLaunchTemplateData$UserData`), which is the
/// form the program travels in.
async fn create_template_with_user_data(router: &MultiServiceRouter, case: &str, name: &str) {
    let user_data = ::base64::engine::general_purpose::STANDARD.encode(init_program());
    let (status, body) = ec2_query(
        router,
        "CreateLaunchTemplate",
        &[
            p("LaunchTemplateName", name),
            p("LaunchTemplateData.ImageId", SEEDED_IMAGE_ID),
            p("LaunchTemplateData.InstanceType", SEEDED_INSTANCE_TYPE),
            p("LaunchTemplateData.UserData", user_data),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateLaunchTemplate for {name:?} expected 200, got {status}: {body}"
    );
}

/// One group with room for a single instance, created holding none: the capacity every row
/// raises FROM.
async fn create_group(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    template: &str,
    subnet: &str,
) {
    let params = vec![
        p("AutoScalingGroupName", name),
        p("LaunchTemplate.LaunchTemplateName", template),
        p("MinSize", "0"),
        p("MaxSize", "1"),
        p("DesiredCapacity", "0"),
        p("VPCZoneIdentifier", subnet),
    ];
    let (status, body) = query(router, "CreateAutoScalingGroup", &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateAutoScalingGroup for {name} expected 200, got {status}: {body}"
    );
}

/// Read `group`'s warm pool until every instance it holds reports `state`, or a generous
/// deadline passes — the CONDITION, never a fixed wait. Answers the ids it last reported.
async fn settled_pool(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    state: &str,
) -> Vec<String> {
    let deadline = Instant::now() + poll_budget();
    loop {
        let (status, body) =
            query(router, "DescribeWarmPool", &[("AutoScalingGroupName", group)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeWarmPool expected 200, got {status}: {body}"
        );
        let ids = tag_values(&body, "InstanceId");
        let states = tag_values(&body, "LifecycleState");
        let settled =
            !ids.is_empty() && states.len() == ids.len() && states.iter().all(|held| held == state);
        if settled || Instant::now() >= deadline {
            return ids;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Read `group` back until every instance it reports is `InService`, or a generous deadline
/// passes. Answers the ids it last reported in service.
async fn settled_group(router: &MultiServiceRouter, case: &str, group: &str) -> Vec<String> {
    let deadline = Instant::now() + poll_budget();
    loop {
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
        let members = list_members(&body, "Instances");
        let in_service: Vec<String> = members
            .iter()
            .filter(|member| tag_value(member, "LifecycleState") == IN_SERVICE)
            .map(|member| tag_value(member, "InstanceId"))
            .collect();
        if (!members.is_empty() && in_service.len() == members.len())
            || Instant::now() >= deadline
        {
            return in_service;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// What Amazon EC2 reports for `instance_id` on ONE read, and `None` when it resolves the id
/// to no instance.
async fn ec2_instance_state(router: &MultiServiceRouter, instance_id: &str) -> Option<String> {
    let (status, body) =
        ec2_query(router, "DescribeInstances", &[p("InstanceId.1", instance_id)]).await;
    (status == 200)
        .then(|| tag_value(&tag_value(&body, "instanceState"), "name"))
        .filter(|state| !state.is_empty())
}

/// Wait until Amazon EC2 reports `instance_id` in `state`, or a generous deadline passes;
/// answers what it last reported.
async fn ec2_instance_settled(
    router: &MultiServiceRouter,
    instance_id: &str,
    state: &str,
) -> Option<String> {
    let deadline = Instant::now() + poll_budget();
    loop {
        let held = ec2_instance_state(router, instance_id).await;
        if held.as_deref() == Some(state) || Instant::now() >= deadline {
            return held;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// What the guest of `instance_id` holds at [`MARKER_PATH`], read out of the account's own
/// Amazon EC2 store — the one place a machine's storage lives. A READ: nothing is
/// materialised for it, so what it answers is what the machine was left holding.
fn guest_marker(engine: &Arc<engine::InMemoryEngine>, instance_id: &str) -> Option<String> {
    let state = ec2::service_state(&**engine).expect("the EC2 store is mounted on this engine");
    let store = state.lock();
    store.read_in_instance_guest(instance_id, MARKER_PATH)
}

/// Run `script` in the guest of `instance_id`, the way the agent inside a guest delivers one.
fn guest_run(
    engine: &Arc<engine::InMemoryEngine>,
    instance_id: &str,
    script: &str,
) -> Option<ec2::GuestRun> {
    let state = ec2::service_state(&**engine).expect("the EC2 store is mounted on this engine");
    let mut store = state.lock();
    store.run_in_instance_guest(instance_id, &[script.to_string()])
}

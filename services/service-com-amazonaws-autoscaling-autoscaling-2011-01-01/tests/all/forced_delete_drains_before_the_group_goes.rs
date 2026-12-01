// SPDX-License-Identifier: CC0-1.0

//! A FORCED delete drains the group before its record goes away.
//!
//! RULE: `DeleteAutoScalingGroup` with `ForceDelete` STARTS the delete — "specifies that the
//! group is to be deleted along with all instances associated with the group, without waiting
//! for all instances to be terminated"
//! (`smithy_query(query="doc",shape="DeleteAutoScalingGroupType",member="ForceDelete")`) — so
//! while the instances it terminated are still ending, `DescribeAutoScalingGroups` goes on
//! reporting the group: under the `Status` the model carries for exactly this state ("the
//! current state of the Auto Scaling group when the DeleteAutoScalingGroup operation is in
//! progress", `smithy_query(query="doc",shape="AutoScalingGroup",member="Status")`), holding
//! the members it is ending. The group stops being reported once those instances have ended
//! in the account's own Amazon EC2 store, and not before — which is what makes the documented
//! way to wait for a group to drain (poll until it is no longer reported) safe for a client
//! that then takes the subnets, security groups or VPC it launched them into down.
//!
//! The table spans what the rule generalises over: how many members the group is ending (one,
//! two), and whether one of them is parked in `Standby` rather than in service — a member the
//! group holds either way. A group with nothing to end is a row too: there is nothing for a
//! client to wait for, so its delete takes the record with it as it answers.
//!
//! Nothing here waits for a span: the drain is watched by looking AGAIN until the group is
//! gone, and the one invariant that must hold at every look — the group is never unreported
//! while an instance of it is still alive — is asserted on each of them.

use std::time::{Duration, Instant};

use smithy_server_runtime::MultiServiceRouter;

use crate::support::{
    borrowed, create_launch_template, ec2_query, emulator, p, query, seed_subnets, tag_value,
    tag_values, SeededSubnet,
};

/// How long a drain here is watched before it is called a failure.
///
/// A BACKSTOP, not a wait: every loop looks again until the condition holds.
const DEADLINE: Duration = Duration::from_secs(60);

/// How long one look waits before looking again.
const LOOK_AGAIN: Duration = Duration::from_millis(20);

/// The launch template every group here launches from.
const TEMPLATE: &str = "lt-force-drain";

/// The `LifecycleState` values this suite reads, spelled as the model's own
/// `com.amazonaws.autoscaling#LifecycleState` enum spells them
/// (`smithy_query(query="shape",shape="LifecycleState")`).
const IN_SERVICE: &str = "InService";
const STANDBY: &str = "Standby";
const TERMINATING: &str = "Terminating";

/// The `AutoScalingGroup$Status` a group whose delete is in progress reports. Written out
/// here rather than read from the crate, so a wrong word in the implementation cannot make a
/// row pass.
const DELETE_IN_PROGRESS: &str = "Delete in progress";

/// The Amazon EC2 instance state an instance that has ENDED reports, as EC2's own
/// `InstanceStateName` enum spells it.
const TERMINATED: &str = "terminated";

/// What `DescribeAutoScalingGroups` answers for one group.
async fn describe(router: &MultiServiceRouter, name: &str) -> String {
    let (status, body) = query(
        router,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", name)],
    )
    .await;
    assert_eq!(
        status, 200,
        "DescribeAutoScalingGroups for {name} expected 200, got {status}: {body}"
    );
    body
}

/// What Amazon EC2 reports as the state of `instance_id`, or `None` when it resolves the id to
/// no instance at all.
async fn ec2_state(router: &MultiServiceRouter, instance_id: &str) -> Option<String> {
    let (status, body) =
        ec2_query(router, "DescribeInstances", &[p("InstanceId.1", instance_id)]).await;
    if status != 200 {
        return None;
    }
    let state = tag_value(&tag_value(&body, "instanceState"), "name");
    (!state.is_empty()).then_some(state)
}

/// Create one group placed in `subnet` with room for `capacity` members and asking for all of
/// them.
async fn create_group(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    subnet: &SeededSubnet,
    capacity: usize,
) {
    let params = vec![
        p("AutoScalingGroupName", name),
        p("LaunchTemplate.LaunchTemplateName", TEMPLATE),
        p("MinSize", "0"),
        p("MaxSize", capacity.max(1).to_string()),
        p("DesiredCapacity", capacity.to_string()),
        p("VPCZoneIdentifier", subnet.id.clone()),
    ];
    let (status, body) = query(router, "CreateAutoScalingGroup", &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateAutoScalingGroup expected 200, got {status}: {body}"
    );
}

/// Look again until the group reports exactly `wanted` members, every one of them in service,
/// and answer their ids.
async fn settled_members(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    wanted: usize,
) -> Vec<String> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let body = describe(router, name).await;
        let ids = tag_values(&body, "InstanceId");
        let states = tag_values(&body, "LifecycleState");
        if ids.len() == wanted && states.iter().all(|state| state == IN_SERVICE) {
            return ids;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {name} to report {wanted} member(s) in service, last read \
             {ids:?} in {states:?}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Post one `DeleteAutoScalingGroup(ForceDelete=true)`.
async fn force_delete(router: &MultiServiceRouter, case: &str, name: &str) {
    let (status, body) = query(
        router,
        "DeleteAutoScalingGroup",
        &[("AutoScalingGroupName", name), ("ForceDelete", "true")],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: a forced delete expected 200, got {status}: {body}"
    );
}

/// One row of the forced-delete table.
struct Row {
    case: &'static str,
    /// How many members the group holds when the delete is asked for.
    members: usize,
    /// Whether one of them is parked in `Standby` first.
    park_one: bool,
}

/// RULE: the group is reported, under the delete-in-progress status and holding the members it
/// is ending, until those instances have ended — and never unreported while one of them is
/// still alive.
#[tokio::test]
async fn a_forced_delete_reports_the_group_until_its_instances_end() {
    let rows = [
        Row {
            case: "one member in service",
            members: 1,
            park_one: false,
        },
        Row {
            case: "two members in service",
            members: 2,
            park_one: false,
        },
        Row {
            case: "two members, one of them parked in Standby",
            members: 2,
            park_one: true,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let (router, engine) = emulator();
        let subnet = seed_subnets(&engine, 1)
            .first()
            .expect("one seeded subnet")
            .clone();
        create_launch_template(&router, TEMPLATE).await;
        let name = format!("asg-force-drain-{index}");
        create_group(&router, case, &name, &subnet, row.members).await;
        let members = settled_members(&router, case, &name, row.members).await;

        if row.park_one {
            let (status, body) = query(
                &router,
                "EnterStandby",
                &[
                    ("AutoScalingGroupName", name.as_str()),
                    ("InstanceIds.member.1", members[0].as_str()),
                    ("ShouldDecrementDesiredCapacity", "true"),
                ],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: EnterStandby expected 200, got {status}: {body}"
            );
            let body = describe(&router, &name).await;
            assert!(
                tag_values(&body, "LifecycleState").contains(&STANDBY.to_string()),
                "case {case:?}: expected a parked member before the delete, got {body}"
            );
        }

        force_delete(&router, case, &name).await;

        // The delete has STARTED: the group is still the account's, reporting the state the
        // model carries for a delete in progress and the members it is ending.
        let body = describe(&router, &name).await;
        assert_eq!(
            tag_value(&body, "AutoScalingGroupName"),
            name,
            "case {case:?}: the group must still be reported while its instances end, got {body}"
        );
        assert_eq!(
            tag_value(&body, "Status"),
            DELETE_IN_PROGRESS,
            "case {case:?}: expected the status {DELETE_IN_PROGRESS:?}, got {body}"
        );
        let reported = tag_values(&body, "InstanceId");
        let states = tag_values(&body, "LifecycleState");
        assert_eq!(
            reported.len(),
            row.members,
            "case {case:?}: expected the {} member(s) it is ending, got {reported:?}",
            row.members
        );
        assert!(
            states.iter().all(|state| state == TERMINATING),
            "case {case:?}: every member of a group being deleted is terminating, got {states:?}"
        );

        // The drain itself: at every look, the group is reported while any of its instances is
        // still alive — which is the whole point of the state above — and once it is no longer
        // reported, every one of them has ended where it lives.
        let deadline = Instant::now() + DEADLINE;
        loop {
            let body = describe(&router, &name).await;
            let present = !tag_values(&body, "AutoScalingGroupName").is_empty();
            let mut ec2_states: Vec<Option<String>> = Vec::new();
            for instance_id in &members {
                ec2_states.push(ec2_state(&router, instance_id).await);
            }
            let alive = ec2_states
                .iter()
                .any(|state| state.as_deref().is_some_and(|state| state != TERMINATED));
            assert!(
                present || !alive,
                "case {case:?}: the group must not stop being reported while an instance of it \
                 is alive, got {ec2_states:?}"
            );
            if !present {
                assert!(
                    ec2_states
                        .iter()
                        .all(|state| state.as_deref().is_none_or(|state| state == TERMINATED)),
                    "case {case:?}: once the group is gone every instance has ended, got \
                     {ec2_states:?}"
                );
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: the group never drained; last read {body}"
            );
            tokio::time::sleep(LOOK_AGAIN).await;
        }
    }
}

/// RULE, the other side of it: a group with nothing to end is removed by the delete itself —
/// there is no instance for a client to wait for, so no delete-in-progress state is reported.
#[tokio::test]
async fn a_forced_delete_of_a_group_holding_nothing_removes_it_at_once() {
    let case = "a group that asks for no capacity and holds no instance";
    let (router, engine) = emulator();
    let subnet = seed_subnets(&engine, 1)
        .first()
        .expect("one seeded subnet")
        .clone();
    create_launch_template(&router, TEMPLATE).await;
    let name = "asg-force-drain-empty";
    create_group(&router, case, name, &subnet, 0).await;

    force_delete(&router, case, name).await;
    let body = describe(&router, name).await;
    assert!(
        tag_values(&body, "AutoScalingGroupName").is_empty(),
        "case {case:?}: a group with nothing to end is gone when the delete answers, got {body}"
    );
}

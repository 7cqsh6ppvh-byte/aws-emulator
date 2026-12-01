// SPDX-License-Identifier: CC0-1.0

//! A group converges on the Availability Zones it DECLARES: a member in a zone it no longer
//! declares is replaced in one it does.
//!
//! RULE: a group's `AvailabilityZones` are "a list of Availability Zones where instances in
//! the Auto Scaling group can be created" and its `VPCZoneIdentifier` is "a comma-separated
//! list of subnet IDs for a virtual private cloud (VPC) where instances in the Auto Scaling
//! group can be created"
//! (`smithy_query(query="doc",shape="UpdateAutoScalingGroupType",member="VPCZoneIdentifier")`),
//! and `AZRebalance` is the process that "balances the number of EC2 instances in the group
//! across the Availability Zones in the region"
//! (`smithy_query(query="doc",shape="ScalingProcessQuery",member="ScalingProcesses")`): so an
//! update that leaves the group declaring neither the zone nor the subnet one of its members
//! stands in makes that member one the group terminates, launching a replacement for the
//! capacity it provided where the group now places capacity. The group converges with no
//! further call from anybody, and ends at the capacity it is configured for, every member of
//! it in a zone it declares.
//!
//! The table spans what the rule generalises over: which declaration the update rewrites (the
//! subnets, the zones), how much capacity the group holds while it is rewritten (one member,
//! two), and whether the group keeps declaring the zone its members stand in — a group whose
//! declaration still admits them moves nothing, which is what tells the rebalance apart from
//! a group that churns its members on every update.
//!
//! A group that has SUSPENDED the process has its members left where they are: "AZRebalance"
//! is what moves them, so suspending it is what a client does to stop the group moving them.
//!
//! Nothing here waits for a span: every wait looks again until the condition holds.

use std::time::{Duration, Instant};

use smithy_server_runtime::MultiServiceRouter;

use crate::support::{
    borrowed, create_launch_template, ec2_query, emulator, p, query, seed_subnets, tag_value,
    tag_values, SeededSubnet,
};

/// How long a convergence here is watched before it is called a failure.
const DEADLINE: Duration = Duration::from_secs(60);

/// How long one look waits before looking again.
const LOOK_AGAIN: Duration = Duration::from_millis(20);

/// The launch template every group here launches from.
const TEMPLATE: &str = "lt-rebalance";

/// The `LifecycleState` of an instance that is in service, spelled as the model's own
/// `com.amazonaws.autoscaling#LifecycleState` enum spells it.
const IN_SERVICE: &str = "InService";

/// The scaling process that balances a group's instances across the zones it declares, as the
/// published catalog of scaling processes names it.
const AZ_REBALANCE: &str = "AZRebalance";

/// How many times the suite reads a group whose rebalance is suspended back: the group's own
/// clock runs on every read, so each read is one chance it had to move the member and did not
/// take.
const LOOKS_AT_A_SUSPENDED_GROUP: usize = 5;

/// One member of a group as this suite reads it: its id, the zone the group places it in and
/// its lifecycle state.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Member {
    id: String,
    zone: String,
    lifecycle_state: String,
}

/// The members one group reports, in the order it reports them.
async fn members(router: &MultiServiceRouter, case: &str, group: &str) -> Vec<Member> {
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
    let ids = tag_values(&body, "InstanceId");
    let zones = tag_values(&body, "AvailabilityZone");
    let states = tag_values(&body, "LifecycleState");
    ids.into_iter()
        .zip(zones)
        .zip(states)
        .map(|((id, zone), lifecycle_state)| Member {
            id,
            zone,
            lifecycle_state,
        })
        .collect()
}

/// Look again until the group reports exactly `wanted` members, all of them in service, every
/// one of them in `zone`; answers them.
async fn settled_in_zone(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    wanted: usize,
    zone: &str,
) -> Vec<Member> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let held = members(router, case, group).await;
        let settled = held.len() == wanted
            && held
                .iter()
                .all(|member| member.lifecycle_state == IN_SERVICE && member.zone == zone);
        if settled {
            return held;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {wanted} member(s) in service in {zone}, last read {held:?}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The subnet Amazon EC2 reports for one instance.
async fn ec2_subnet(router: &MultiServiceRouter, case: &str, instance_id: &str) -> String {
    let (status, body) =
        ec2_query(router, "DescribeInstances", &[p("InstanceId.1", instance_id)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeInstances for {instance_id} expected 200, got {status}: {body}"
    );
    tag_value(&body, "subnetId")
}

/// Which declaration an update rewrites.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Declaration {
    /// `VPCZoneIdentifier`, naming the subnet the group places capacity in.
    Subnets,
    /// `AvailabilityZones`, naming the zone it places capacity in.
    Zones,
}

/// One row of the rebalance table.
struct Row {
    case: &'static str,
    declaration: Declaration,
    /// How much capacity the group holds while its declaration is rewritten.
    capacity: usize,
    /// Whether the update MOVES the group to the second subnet's zone, or restates the one it
    /// already declares.
    moves: bool,
}

/// RULE: the members of a group end up in the zones the group declares, whichever way the
/// declaration was rewritten — and stay where they are when it still admits them.
#[tokio::test]
async fn a_group_converges_on_the_zones_it_declares() {
    let rows = [
        Row {
            case: "the subnets rewritten to a subnet in another zone, one member",
            declaration: Declaration::Subnets,
            capacity: 1,
            moves: true,
        },
        Row {
            case: "the subnets rewritten to a subnet in another zone, two members",
            declaration: Declaration::Subnets,
            capacity: 2,
            moves: true,
        },
        Row {
            case: "the zones rewritten to another zone, one member",
            declaration: Declaration::Zones,
            capacity: 1,
            moves: true,
        },
        Row {
            case: "the subnets restated: the group still declares the zone its member is in",
            declaration: Declaration::Subnets,
            capacity: 1,
            moves: false,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let (router, engine) = emulator();
        let subnets = seed_subnets(&engine, 2);
        let first: SeededSubnet = subnets[0].clone();
        let second: SeededSubnet = subnets[1].clone();
        assert_ne!(
            first.zone, second.zone,
            "case {case:?}: the two seeded subnets must be in different zones, got \
             {first:?} and {second:?}"
        );
        create_launch_template(&router, TEMPLATE).await;

        let group = format!("asg-rebalance-{index}");
        let create = vec![
            p("AutoScalingGroupName", group.clone()),
            p("LaunchTemplate.LaunchTemplateName", TEMPLATE),
            p("MinSize", row.capacity.to_string()),
            p("MaxSize", row.capacity.to_string()),
            p("DesiredCapacity", row.capacity.to_string()),
            p("VPCZoneIdentifier", first.id.clone()),
        ];
        let (status, body) = query(&router, "CreateAutoScalingGroup", &borrowed(&create)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateAutoScalingGroup expected 200, got {status}: {body}"
        );
        let before =
            settled_in_zone(&router, case, &group, row.capacity, &first.zone).await;

        let target = if row.moves { &second } else { &first };
        let update = match row.declaration {
            Declaration::Subnets => vec![
                p("AutoScalingGroupName", group.clone()),
                p("VPCZoneIdentifier", target.id.clone()),
            ],
            Declaration::Zones => vec![
                p("AutoScalingGroupName", group.clone()),
                p("AvailabilityZones.member.1", target.zone.clone()),
                // The group places capacity in the subnets it declares, so a move stated as a
                // zone moves the subnet with it: a subnet outside the group's zones is not one
                // of its placements.
                p("VPCZoneIdentifier", target.id.clone()),
            ],
        };
        let (status, body) = query(&router, "UpdateAutoScalingGroup", &borrowed(&update)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: UpdateAutoScalingGroup expected 200, got {status}: {body}"
        );

        let after = settled_in_zone(&router, case, &group, row.capacity, &target.zone).await;
        let moved: Vec<&Member> = after
            .iter()
            .filter(|member| !before.iter().any(|old| old.id == member.id))
            .collect();
        if row.moves {
            assert_eq!(
                moved.len(),
                row.capacity,
                "case {case:?}: every member must be replaced in the declared zone, got {after:?} \
                 out of {before:?}"
            );
            for member in &after {
                let subnet = ec2_subnet(&router, case, &member.id).await;
                assert_eq!(
                    subnet, target.id,
                    "case {case:?}: Amazon EC2 must report {} in the declared subnet, got \
                     {subnet:?}",
                    member.id
                );
            }
        } else {
            assert!(
                moved.is_empty(),
                "case {case:?}: a declaration that still admits the members moves none, got \
                 {after:?} out of {before:?}"
            );
        }
    }
}

/// RULE, the other side of it: a group that has suspended `AZRebalance` leaves its members
/// where they are, however its declaration is rewritten.
#[tokio::test]
async fn a_suspended_rebalance_leaves_the_members_where_they_are() {
    let case = "AZRebalance suspended, the group moved to a subnet in another zone";
    let (router, engine) = emulator();
    let subnets = seed_subnets(&engine, 2);
    create_launch_template(&router, TEMPLATE).await;
    let group = "asg-rebalance-suspended";
    let create = vec![
        p("AutoScalingGroupName", group),
        p("LaunchTemplate.LaunchTemplateName", TEMPLATE),
        p("MinSize", "1"),
        p("MaxSize", "1"),
        p("DesiredCapacity", "1"),
        p("VPCZoneIdentifier", subnets[0].id.clone()),
    ];
    let (status, body) = query(&router, "CreateAutoScalingGroup", &borrowed(&create)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateAutoScalingGroup expected 200, got {status}: {body}"
    );
    let before = settled_in_zone(&router, case, group, 1, &subnets[0].zone).await;

    let (status, body) = query(
        &router,
        "SuspendProcesses",
        &[
            ("AutoScalingGroupName", group),
            ("ScalingProcesses.member.1", AZ_REBALANCE),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: SuspendProcesses expected 200, got {status}: {body}"
    );
    let (status, body) = query(
        &router,
        "UpdateAutoScalingGroup",
        &[
            ("AutoScalingGroupName", group),
            ("VPCZoneIdentifier", subnets[1].id.as_str()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: UpdateAutoScalingGroup expected 200, got {status}: {body}"
    );

    // Looked at again and again: a member the group would move is moved by the group's own
    // clock, which every read of the group runs — so a run of reads is every chance the group
    // gets to move it. It reports the member it already held, in the zone it already stood in,
    // on every one of them.
    for look in 0..LOOKS_AT_A_SUSPENDED_GROUP {
        let held = members(&router, case, group).await;
        assert_eq!(
            held, before,
            "case {case:?}: look {look}: a group with the rebalance suspended leaves its member \
             where it is"
        );
    }
}

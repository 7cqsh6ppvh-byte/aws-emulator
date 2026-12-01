// SPDX-License-Identifier: CC0-1.0

//! What a group's own configuration gives the instances it launches: the PLACEMENT GROUP they
//! go into, and the PURCHASE OPTION they are bought under.
//!
//! RULE 1: "the name of the placement group into which to launch your instances"
//! (`smithy_query(query="doc",shape="CreateAutoScalingGroupType",member="PlacementGroup")`) is
//! the GROUP's placement, so every instance Amazon EC2 Auto Scaling launches for it is placed
//! in that placement group and Amazon EC2 reports the instance's `Placement.GroupName` as
//! that name. A name no placement group of the account answers to places the instance in none
//! — the placement is resolved against the account's own placement groups, the service that
//! owns them.
//!
//! RULE 2: a group launching under a mixed instances policy spreads its capacity over
//! On-Demand and Spot Instances as that policy's `InstancesDistribution` states — "the
//! minimum amount of the Auto Scaling group's capacity that must be fulfilled by On-Demand
//! Instances … Default: 0" (`InstancesDistribution$OnDemandBaseCapacity`) and "controls the
//! percentages of On-Demand Instances and Spot Instances for your additional capacity beyond
//! `OnDemandBaseCapacity` … If set to 100, only On-Demand Instances are used. Default: 100"
//! (`smithy_query(query="doc",shape="InstancesDistribution",
//! member="OnDemandPercentageAboveBaseCapacity")`) — so a Spot unit of that capacity is bought
//! with a Spot Instance request of the account and Amazon EC2 reports the instance that
//! fulfilled it as a Spot Instance ("`spot` - the instance is a Spot Instance",
//! `Instance$InstanceLifecycle`), naming that request.
//!
//! The table spans what the two rules generalise over: whether the group names a placement
//! group (and whether the account holds one of that name), whether it launches from a mixed
//! instances policy at all, the percentage that policy states (0, 100, left out — the
//! documented default), the base capacity below that percentage (0, 1), and how many
//! instances the group holds, so a split BETWEEN the units of one group's capacity is read
//! rather than only a group that is all one thing.
//!
//! Every wait here looks again until the group has settled rather than for a span.

use std::time::{Duration, Instant};

use smithy_server_runtime::MultiServiceRouter;

use crate::support::{
    borrowed, create_launch_template, ec2_query, emulator, element_or_absent, p, query,
    seed_subnets, tag_value, tag_values, SeededSubnet,
};

/// How long a wait for the group to settle may take before the suite calls it a failure.
const DEADLINE: Duration = Duration::from_secs(60);

/// How long one look waits before looking again.
const LOOK_AGAIN: Duration = Duration::from_millis(20);

/// The launch template every group here launches from.
const TEMPLATE: &str = "lt-purchase";

/// The `LifecycleState` of an instance that is in service, spelled as the model's own
/// `com.amazonaws.autoscaling#LifecycleState` enum spells it.
const IN_SERVICE: &str = "InService";

/// The `InstanceLifecycle` Amazon EC2 reports for a Spot Instance: "`spot` - the instance is a
/// Spot Instance" (`Instance$InstanceLifecycle`). Written out here rather than read from a
/// crate, so a wrong word in the implementation cannot make a row pass.
const SPOT: &str = "spot";

/// The placement-group strategy the suite's placement groups are created with: "`cluster` - A
/// cluster placement group is a logical grouping of instances within a single Availability
/// Zone" (`CreatePlacementGroupRequest$Strategy`), which is the strategy an Auto Scaling
/// group's own `PlacementGroup` documents a note about.
const CLUSTER: &str = "cluster";

/// Which purchase option one unit of a group's capacity must be bought under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Purchase {
    /// Amazon EC2 reports no `InstanceLifecycle` and no Spot Instance request for it.
    OnDemand,
    /// Amazon EC2 reports it as a Spot Instance, fulfilling a request of the account.
    Spot,
}

/// What Amazon EC2 reports about one instance: where it is placed, and what it was bought as.
#[derive(Debug)]
struct Reported {
    placement_group: String,
    instance_lifecycle: Option<String>,
    spot_instance_request_id: Option<String>,
}

/// Read Amazon EC2's own report of one instance.
async fn reported(router: &MultiServiceRouter, case: &str, instance_id: &str) -> Reported {
    let (status, body) =
        ec2_query(router, "DescribeInstances", &[p("InstanceId.1", instance_id)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeInstances for {instance_id} expected 200, got {status}: {body}"
    );
    Reported {
        placement_group: tag_value(&tag_value(&body, "placement"), "groupName"),
        instance_lifecycle: element_or_absent(&body, "instanceLifecycle").map(str::to_string),
        spot_instance_request_id: element_or_absent(&body, "spotInstanceRequestId")
            .map(str::to_string),
    }
}

/// Create the placement group `name` in the account's own Amazon EC2 store, through that
/// service's own wire: a placement group is Amazon EC2's resource.
async fn create_placement_group(router: &MultiServiceRouter, case: &str, name: &str) {
    let (status, body) = ec2_query(
        router,
        "CreatePlacementGroup",
        &[p("GroupName", name), p("Strategy", CLUSTER)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreatePlacementGroup expected 200, got {status}: {body}"
    );
}

/// Look again until the group reports exactly `wanted` members, every one of them in service,
/// and answer their ids in the order the group reports them — which is the order it launched
/// them, and so the order its capacity's units were bought in.
async fn settled_members(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    wanted: usize,
) -> Vec<String> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let (status, body) = query(
            router,
            "DescribeAutoScalingGroups",
            &[("AutoScalingGroupNames.member.1", name)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeAutoScalingGroups expected 200, got {status}: {body}"
        );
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

/// Whether the account's Spot Instance requests report `instance_id` as the instance that
/// fulfilled the request `request_id`.
async fn spot_request_holds(
    router: &MultiServiceRouter,
    case: &str,
    request_id: &str,
    instance_id: &str,
) -> bool {
    let (status, body) = ec2_query(
        router,
        "DescribeSpotInstanceRequests",
        &[p("SpotInstanceRequestId.1", request_id)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeSpotInstanceRequests expected 200, got {status}: {body}"
    );
    tag_value(&body, "instanceId") == instance_id
        && tag_value(&body, "spotInstanceRequestId") == request_id
}

/// What a row's group launches from and how it spreads its capacity.
struct Row {
    case: &'static str,
    /// The placement group the group names, and whether the account holds one under that name.
    placement_group: Option<(&'static str, bool)>,
    /// Whether the group launches from a mixed instances policy, and the distribution members
    /// it states, as `(member, value)` pairs.
    distribution: Option<&'static [(&'static str, &'static str)]>,
    /// How much capacity the group holds.
    capacity: usize,
    /// What each unit of that capacity must be bought as, in launch order.
    purchases: &'static [Purchase],
}

/// RULE 1 and RULE 2 together, over the table: the instances a group launches report the
/// placement group the group names, and the purchase option its distribution buys them under.
#[tokio::test]
async fn a_groups_launches_carry_its_placement_and_purchase_option() {
    let rows = [
        Row {
            case: "a placement group the account holds, launching from the group's template",
            placement_group: Some(("pg-held", true)),
            distribution: None,
            capacity: 1,
            purchases: &[Purchase::OnDemand],
        },
        Row {
            case: "a placement group the account holds, two instances",
            placement_group: Some(("pg-held-two", true)),
            distribution: None,
            capacity: 2,
            purchases: &[Purchase::OnDemand, Purchase::OnDemand],
        },
        Row {
            case: "a name no placement group of the account answers to",
            placement_group: Some(("pg-never-created", false)),
            distribution: None,
            capacity: 1,
            purchases: &[Purchase::OnDemand],
        },
        Row {
            case: "a mixed instances policy with no On-Demand above a zero base: all Spot",
            placement_group: None,
            distribution: Some(&[("OnDemandPercentageAboveBaseCapacity", "0")]),
            capacity: 2,
            purchases: &[Purchase::Spot, Purchase::Spot],
        },
        Row {
            case: "a mixed instances policy leaving the percentage out: the documented default \
                   of 100, so all On-Demand",
            placement_group: None,
            distribution: Some(&[]),
            capacity: 1,
            purchases: &[Purchase::OnDemand],
        },
        Row {
            case: "a mixed instances policy stating 100 per cent: all On-Demand",
            placement_group: None,
            distribution: Some(&[("OnDemandPercentageAboveBaseCapacity", "100")]),
            capacity: 1,
            purchases: &[Purchase::OnDemand],
        },
        Row {
            case: "no On-Demand above a base of one: the base unit is On-Demand and the unit \
                   above it is Spot",
            placement_group: None,
            distribution: Some(&[
                ("OnDemandBaseCapacity", "1"),
                ("OnDemandPercentageAboveBaseCapacity", "0"),
            ]),
            capacity: 2,
            purchases: &[Purchase::OnDemand, Purchase::Spot],
        },
        Row {
            case: "half the capacity above the base On-Demand: the share is counted across the \
                   group's units",
            placement_group: None,
            distribution: Some(&[("OnDemandPercentageAboveBaseCapacity", "50")]),
            capacity: 2,
            purchases: &[Purchase::OnDemand, Purchase::Spot],
        },
        Row {
            case: "a placement group and a Spot-only policy together",
            placement_group: Some(("pg-spot", true)),
            distribution: Some(&[("OnDemandPercentageAboveBaseCapacity", "0")]),
            capacity: 1,
            purchases: &[Purchase::Spot],
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let (router, engine) = emulator();
        let subnet: SeededSubnet = seed_subnets(&engine, 1)
            .first()
            .expect("one seeded subnet")
            .clone();
        create_launch_template(&router, TEMPLATE).await;
        if let Some((placement_group, held)) = row.placement_group {
            if held {
                create_placement_group(&router, case, placement_group).await;
            }
        }

        let name = format!("asg-purchase-{index}");
        let mut params = vec![
            p("AutoScalingGroupName", name.clone()),
            p("MinSize", "0"),
            p("MaxSize", row.capacity.max(1).to_string()),
            p("DesiredCapacity", row.capacity.to_string()),
            p("VPCZoneIdentifier", subnet.id.clone()),
        ];
        match row.distribution {
            Some(members) => {
                params.push(p(
                    "MixedInstancesPolicy.LaunchTemplate.LaunchTemplateSpecification.\
                     LaunchTemplateName",
                    TEMPLATE,
                ));
                for (member, value) in members {
                    params.push(p(
                        &format!("MixedInstancesPolicy.InstancesDistribution.{member}"),
                        *value,
                    ));
                }
            }
            None => params.push(p("LaunchTemplate.LaunchTemplateName", TEMPLATE)),
        }
        if let Some((placement_group, _)) = row.placement_group {
            params.push(p("PlacementGroup", placement_group));
        }
        let (status, body) = query(&router, "CreateAutoScalingGroup", &borrowed(&params)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateAutoScalingGroup expected 200, got {status}: {body}"
        );

        let members = settled_members(&router, case, &name, row.capacity).await;
        assert_eq!(
            members.len(),
            row.purchases.len(),
            "case {case:?}: the table states one purchase option per member, got {members:?}"
        );

        for (unit, (instance_id, purchase)) in members.iter().zip(row.purchases).enumerate() {
            let reported = reported(&router, case, instance_id).await;
            // RULE 1: the placement the GROUP names, resolved against the account's own
            // placement groups — and no placement at all for a name none of them answers to.
            let expected_placement = match row.placement_group {
                Some((placement_group, true)) => placement_group,
                _ => "",
            };
            assert_eq!(
                reported.placement_group, expected_placement,
                "case {case:?}: unit {unit} ({instance_id}) must be placed in \
                 {expected_placement:?}, got {reported:?}"
            );
            // RULE 2: what that unit of the group's capacity was bought as.
            match purchase {
                Purchase::OnDemand => {
                    assert_eq!(
                        reported.instance_lifecycle, None,
                        "case {case:?}: unit {unit} ({instance_id}) is On-Demand, so Amazon EC2 \
                         reports no lifecycle for it, got {reported:?}"
                    );
                    assert_eq!(
                        reported.spot_instance_request_id, None,
                        "case {case:?}: unit {unit} ({instance_id}) fulfils no Spot request, got \
                         {reported:?}"
                    );
                }
                Purchase::Spot => {
                    assert_eq!(
                        reported.instance_lifecycle.as_deref(),
                        Some(SPOT),
                        "case {case:?}: unit {unit} ({instance_id}) is Spot capacity, got \
                         {reported:?}"
                    );
                    let request_id = reported
                        .spot_instance_request_id
                        .clone()
                        .unwrap_or_else(|| {
                            panic!(
                                "case {case:?}: unit {unit} ({instance_id}) must name the Spot \
                                 request it fulfilled, got {reported:?}"
                            )
                        });
                    assert!(
                        spot_request_holds(&router, case, &request_id, instance_id).await,
                        "case {case:?}: the account's Spot request {request_id} must report \
                         {instance_id} as the instance that fulfilled it"
                    );
                }
            }
        }
    }
}

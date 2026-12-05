// SPDX-License-Identifier: CC0-1.0

//! An Auto Scaling group's notifications follow the group into whichever Availability Zone
//! its instance type is offered in — over the WHOLE mounted service set, from the zone the
//! account's Amazon EC2 reports an offering in to the queue subscribed to the group's topic.
//!
//! The RULE under test: **a group configured with `PutNotificationConfiguration` publishes
//! each event type that configuration names onto the topic it names — the configuration
//! itself as `autoscaling:TEST_NOTIFICATION`, every instance it launches as
//! `autoscaling:EC2_INSTANCE_LAUNCH` and every instance it terminates as
//! `autoscaling:EC2_INSTANCE_TERMINATE` — whatever placement the group was given, each
//! notification naming the instance that moved, the activity that moved it and the placement
//! that instance was given.** The placement is not part of the selection: a group is told
//! about its own instances wherever Amazon EC2 put them.
//!
//! What this suite adds to its siblings is the PLACEMENT dimension of that rule, which is
//! also the step a client takes before it creates the group: it asks Amazon EC2 which zones
//! offer the instance type it wants to run and subnets one of them.
//! [`crate::asg_notification_configurations_reach_only_their_topics`] pins the selection (one
//! configured and one unconfigured topic, the read-back, the one-pair-at-a-time delete) for a
//! group in a single zone, and [`crate::asg_notifications_for_an_endpoint_addressed_client`]
//! pins the same chain on the started binary. Neither reads the offering catalog, so neither
//! can see a zone whose instances a group launches and never announces.
//!
//! The rows are the catalog's own: every Availability Zone
//! `DescribeInstanceTypeOfferings(LocationType=availability-zone, Filters=instance-type)`
//! reports an offering of [`INSTANCE_TYPE`] in — the same read a client makes to choose a
//! subnet — so the table spans the zones the account really has rather than a zone letter
//! written out here, and it covers the zones beside the first one, which no report has cited.
//! Every wait is on a CONDITION under one generous deadline; nothing here asserts how fast
//! the emulator answers.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::asg_notification_configurations_reach_only_their_topics::{
    await_instances_in, configured_pairs, drain, drain_until, given_launch_template,
};
use crate::autoscaling_notification_reaches_its_subscribed_queue::{autoscaling, ec2};
use crate::cloudwatch_alarm_action_reaches_its_subscribed_queue::{
    given_topic_with_subscriber, router, Grant,
};
use crate::query_wire::{block_of, element, elements, members_of};

/// The three event types this suite configures and reads, spelled out here rather than
/// imported from the service crate, so a wrong constant in the implementation cannot make
/// this suite pass.
const TEST_NOTIFICATION: &str = "autoscaling:TEST_NOTIFICATION";
const INSTANCE_LAUNCH: &str = "autoscaling:EC2_INSTANCE_LAUNCH";
const INSTANCE_TERMINATE: &str = "autoscaling:EC2_INSTANCE_TERMINATE";

/// The instance type the groups below run, and the one the zone catalog is read for: the
/// type a client that wants a small general-purpose instance asks for.
const INSTANCE_TYPE: &str = "t3.micro";

/// The Region the whole wiring of this suite lives in.
const REGION: &str = "us-west-2";

/// The `LifecycleState` of a group member that has come into service.
const IN_SERVICE: &str = "InService";

/// The Availability Zones of `region` that offer `instance_type`, read the way a client
/// choosing a subnet reads them: Amazon EC2's own offering catalog
/// (`DescribeInstanceTypeOfferings` with `LocationType=availability-zone` and the
/// `instance-type` filter).
async fn zones_offering(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    instance_type: &str,
) -> Vec<String> {
    let reported = ec2(
        router,
        case,
        region,
        "DescribeInstanceTypeOfferings",
        &[
            ("LocationType", "availability-zone"),
            ("Filter.1.Name", "instance-type"),
            ("Filter.1.Value.1", instance_type),
            ("MaxResults", "1000"),
        ],
    )
    .await;
    elements(&reported, "location")
}

/// The `(instance id, Availability Zone)` pairs the group `name` reports in `LifecycleState`
/// `state` right now.
async fn placed_members(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    name: &str,
    state: &str,
) -> Vec<(String, String)> {
    let described = autoscaling(
        router,
        case,
        region,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", name)],
    )
    .await;
    let list = block_of(&described, "Instances").unwrap_or_default();
    members_of(list)
        .into_iter()
        .filter_map(|member| {
            let id = elements(member, "InstanceId").into_iter().next()?;
            let lifecycle = elements(member, "LifecycleState").into_iter().next()?;
            let zone = elements(member, "AvailabilityZone").into_iter().next()?;
            (lifecycle == state).then_some((id, zone))
        })
        .collect()
}

/// A subnet of a VPC of this account in `zone`, which is where the group of that row places
/// its instances.
async fn given_subnet_in(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    zone: &str,
) -> String {
    let vpc = element(
        &ec2(
            router,
            case,
            region,
            "CreateVpc",
            &[("CidrBlock", "10.0.0.0/16")],
        )
        .await,
        "vpcId",
    );
    element(
        &ec2(
            router,
            case,
            region,
            "CreateSubnet",
            &[
                ("VpcId", &vpc),
                ("CidrBlock", "10.0.1.0/24"),
                ("AvailabilityZone", zone),
            ],
        )
        .await,
        "subnetId",
    )
}

/// RULE: whichever offered zone a group is subnetted into, its configured topic is confirmed
/// and then told about the instance the group gains and loses there — and the topic no
/// configuration of that group names is told nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_groups_notifications_follow_it_into_every_offered_zone() {
    // The catalog's own rows, read off a router of its own: a zone this account is offered
    // no such instance in is not one a client would subnet into.
    let catalog = router();
    let zones = zones_offering(&catalog, "the offering catalog", REGION, INSTANCE_TYPE).await;
    assert!(
        zones.len() > 1,
        "the offering catalog must report more than one zone offering {INSTANCE_TYPE} in \
         {REGION} for this table to span placements, got {zones:?}"
    );

    for zone in &zones {
        let case = format!("a group subnetted into {zone}");
        let case = case.as_str();
        let router = router();
        let (topic, queue) =
            given_topic_with_subscriber(&router, case, REGION, "asg-zone", Grant::ScopedToTopic)
                .await;
        // A second topic of the same account, named by no configuration of this group: the
        // "and onto no other topic" half of the rule, read after a delivery to the first one
        // has already been observed.
        let (dark, dark_queue) = given_topic_with_subscriber(
            &router,
            case,
            REGION,
            "asg-zone-dark",
            Grant::ScopedToTopic,
        )
        .await;

        let subnet = given_subnet_in(&router, case, REGION, zone).await;
        let template = "asg-zone-template";
        given_launch_template(&router, case, REGION, template).await;

        let group = "asg-zone-group";
        autoscaling(
            &router,
            case,
            REGION,
            "CreateAutoScalingGroup",
            &[
                ("AutoScalingGroupName", group),
                ("MinSize", "0"),
                ("MaxSize", "1"),
                ("DesiredCapacity", "0"),
                ("DefaultCooldown", "0"),
                ("HealthCheckGracePeriod", "0"),
                ("LaunchTemplate.LaunchTemplateName", template),
                ("VPCZoneIdentifier", &subnet),
            ],
        )
        .await;
        let arn = element(
            &autoscaling(
                &router,
                case,
                REGION,
                "DescribeAutoScalingGroups",
                &[("AutoScalingGroupNames.member.1", group)],
            )
            .await,
            "AutoScalingGroupARN",
        );

        autoscaling(
            &router,
            case,
            REGION,
            "PutNotificationConfiguration",
            &[
                ("AutoScalingGroupName", group),
                ("TopicARN", &topic),
                ("NotificationTypes.member.1", INSTANCE_LAUNCH),
                ("NotificationTypes.member.2", INSTANCE_TERMINATE),
            ],
        )
        .await;
        let pairs = configured_pairs(&router, case, REGION, group).await;
        assert_eq!(
            pairs,
            vec![
                (topic.clone(), INSTANCE_LAUNCH.to_string()),
                (topic.clone(), INSTANCE_TERMINATE.to_string()),
            ],
            "case {case:?}: the configuration must read back as the two pairs it stored, got \
             {pairs:?}"
        );

        // The configuration confirms itself on the topic it named, which is what tells a
        // client the pipe carries this group's notifications at all — owed by naming the
        // target rather than by naming this event, so a group configured for the lifecycle
        // events alone is confirmed too.
        let confirmations = drain_until(&router, case, REGION, &queue, TEST_NOTIFICATION, 1).await;
        assert_eq!(
            confirmations.len(),
            1,
            "case {case:?}: {topic} must receive one {TEST_NOTIFICATION}, got {confirmations:?}"
        );
        assert_eq!(
            confirmations[0].0["TopicArn"],
            json!(topic),
            "case {case:?}: the envelope must name the topic it was published to, got {}",
            confirmations[0].0
        );
        assert_eq!(
            confirmations[0].1["AutoScalingGroupARN"],
            json!(arn),
            "case {case:?}: the confirmation must name the group's ARN, got {}",
            confirmations[0].1
        );

        autoscaling(
            &router,
            case,
            REGION,
            "SetDesiredCapacity",
            &[("AutoScalingGroupName", group), ("DesiredCapacity", "1")],
        )
        .await;
        let held = await_instances_in(&router, case, REGION, group, IN_SERVICE, 1).await;
        assert_eq!(
            held.len(),
            1,
            "case {case:?}: the group must report one {IN_SERVICE} instance, got {held:?}"
        );
        let placed = placed_members(&router, case, REGION, group, IN_SERVICE).await;
        assert_eq!(
            placed,
            vec![(held[0].clone(), zone.clone())],
            "case {case:?}: the group's member must be placed in the zone it was subnetted \
             into, got {placed:?}"
        );

        let launched = drain_until(&router, case, REGION, &queue, INSTANCE_LAUNCH, 1).await;
        assert_eq!(
            launched.len(),
            1,
            "case {case:?}: one {INSTANCE_LAUNCH} must be delivered, got {launched:?}"
        );
        let launch = &launched[0].1;
        assert_eq!(
            launch["EC2InstanceId"],
            json!(held[0]),
            "case {case:?}: the launch must name the instance the group holds, got {launch}"
        );
        assert_eq!(
            launch["Details"]["Availability Zone"],
            json!(zone),
            "case {case:?}: the launch must report the placement the instance was given, got \
             {launch}"
        );
        assert_eq!(
            launch["Details"]["Subnet ID"],
            json!(subnet),
            "case {case:?}: the launch must report the subnet the instance was placed in, got \
             {launch}"
        );

        autoscaling(
            &router,
            case,
            REGION,
            "SetDesiredCapacity",
            &[("AutoScalingGroupName", group), ("DesiredCapacity", "0")],
        )
        .await;
        let terminated = drain_until(&router, case, REGION, &queue, INSTANCE_TERMINATE, 1).await;
        assert_eq!(
            terminated.len(),
            1,
            "case {case:?}: one {INSTANCE_TERMINATE} must be delivered, got {terminated:?}"
        );
        let termination = &terminated[0].1;
        assert_eq!(
            termination["EC2InstanceId"],
            json!(held[0]),
            "case {case:?}: the termination must name the instance that left, got {termination}"
        );
        assert_eq!(
            termination["Details"]["Availability Zone"],
            json!(zone),
            "case {case:?}: the termination must report the placement the instance had, got \
             {termination}"
        );

        // The two notifications report the two activities the group's own log reports.
        let activities = elements(
            &autoscaling(
                &router,
                case,
                REGION,
                "DescribeScalingActivities",
                &[("AutoScalingGroupName", group)],
            )
            .await,
            "ActivityId",
        );
        let moved_by = [
            launch["ActivityId"].as_str().unwrap_or_default(),
            termination["ActivityId"].as_str().unwrap_or_default(),
        ];
        assert_ne!(
            moved_by[0], moved_by[1],
            "case {case:?}: the launch and the termination are different activities, got {} \
             twice",
            moved_by[0]
        );
        for activity in moved_by {
            assert!(
                activities.contains(&activity.to_string()),
                "case {case:?}: {activity} must be one of the group's scaling activities, got \
                 {activities:?}"
            );
        }

        // Read against a pipe already known to have carried three notifications: an empty
        // dark queue is the selection and not a delivery still in flight.
        let withheld: Vec<Value> = drain(&router, case, REGION, &dark_queue)
            .await
            .into_iter()
            .map(|(_, document)| document)
            .collect();
        assert!(
            withheld.is_empty(),
            "case {case:?}: {dark} is named by no configuration of the group and must receive \
             nothing, got {withheld:?}"
        );
    }
}

// SPDX-License-Identifier: CC0-1.0

//! The instance state changes a FLEET call makes, published end to end over the wire.
//!
//! THE RULE: Amazon EC2 publishes every state an instance moves INTO onto the account's
//! default EventBridge bus as `source` `aws.ec2` / `detail-type`
//! `EC2 Instance State-change Notification`, whichever CALL made the move — the event is about
//! the instance's move, not about the operation that asked for it. So a call that takes a
//! fleet's instances down (an EC2 Fleet deleted with its instances, a Spot Fleet request
//! cancelled with its instances, a Spot Fleet scaled down below the capacity it is holding)
//! publishes the `shutting-down` it put each instance in and the `terminated` the clock then
//! owes it, exactly as `TerminateInstances` does; and a call that moved NO instance (a
//! deletion that leaves the instances running, a scale-down under a policy that keeps them)
//! publishes nothing, however much else it changed.
//!
//! The rows span what the rule generalises over: WHICH door made the move (a fleet deletion, a
//! fleet cancellation, a capacity modification, and a caller naming the instance itself) and
//! whether that door really moved an instance.
//!
//! Beside `super::instance_state_change_notifications`, which pins the moves a launch, a stop,
//! a start and a termination publish, this suite is about the doors whose subject is a FLEET:
//! the instances it placed move when the fleet is taken down, and that move is published for
//! whatever watches an instance's lifecycle.
//!
//! Nothing here reads this crate's own state except the published image catalog a launch has to
//! name: AWS KMS, EventBridge and Amazon SQS are mounted BESIDE Amazon EC2 on one engine
//! through the shared harness [`super::instance_event_bus`], exactly as the assembled router
//! mounts them, and every event is read off the queue a real rule on the real default bus
//! delivered it to.

use std::time::Instant;

use ec2::state::{
    ComAmazonawsEc2Amazonec2State as Ec2State, EXCESS_CAPACITY_NO_TERMINATION, FLEET_TYPE_MAINTAIN,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{element, elements, indexed};
use super::instance_event_bus::{
    POLL_DEADLINE, POLL_INTERVAL, SHUTTING_DOWN, TERMINATED, Watcher, ec2_ok, emulator,
    envelope_states, p, watched_queue,
};

/// The Region every call here is signed for.
const REGION: &str = "us-west-2";

/// The ARN of the IAM role a Spot Fleet request grants the fleet. Its account is NOT this
/// emulator's: the role is the caller's.
const FLEET_ROLE: &str = "arn:aws:iam::000000000000:role/aws-ec2-spot-fleet-tagging-role";

/// An AMI of the published catalog a fresh account can already see, read out of the service's
/// OWN state rather than written here, because a launch template and a launch specification
/// must name an image the account can resolve.
fn image_id() -> String {
    Ec2State::default()
        .images
        .keys()
        .next()
        .cloned()
        .expect("a fresh account must publish at least one image")
}

/// One launch template naming the published image, answering its `LaunchTemplateId`.
async fn launch_template(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let body = ec2_ok(
        router,
        REGION,
        case,
        "CreateLaunchTemplate",
        &[
            p("LaunchTemplateName", name),
            p("LaunchTemplateData.ImageId", image_id()),
            p("LaunchTemplateData.InstanceType", "t3.micro"),
        ],
    )
    .await;
    element(&body, "launchTemplateId")
        .unwrap_or_else(|| panic!("case {case:?}: no launchTemplateId in {body}"))
}

/// One EC2 Fleet of type `fleet_type` asking for `capacity` units, answering its `FleetId`.
async fn ec2_fleet(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    fleet_type: &str,
    capacity: u32,
) -> String {
    let template_id = launch_template(router, case, name).await;
    let body = ec2_ok(
        router,
        REGION,
        case,
        "CreateFleet",
        &[
            p(
                "LaunchTemplateConfigs.1.LaunchTemplateSpecification.LaunchTemplateId",
                template_id,
            ),
            p("Type", fleet_type),
            p(
                "TargetCapacitySpecification.TotalTargetCapacity",
                capacity.to_string(),
            ),
        ],
    )
    .await;
    element(&body, "fleetId").unwrap_or_else(|| panic!("case {case:?}: no fleetId in {body}"))
}

/// One Spot Fleet request for `capacity` units, answering its `SpotFleetRequestId`.
async fn spot_fleet(router: &MultiServiceRouter, case: &str, capacity: u32) -> String {
    let body = ec2_ok(
        router,
        REGION,
        case,
        "RequestSpotFleet",
        &[
            p("SpotFleetRequestConfig.IamFleetRole", FLEET_ROLE),
            p(
                "SpotFleetRequestConfig.TargetCapacity",
                capacity.to_string(),
            ),
            p(
                "SpotFleetRequestConfig.LaunchSpecifications.1.ImageId",
                image_id(),
            ),
            p(
                "SpotFleetRequestConfig.LaunchSpecifications.1.InstanceType",
                "t3.micro",
            ),
        ],
    )
    .await;
    element(&body, "spotFleetRequestId")
        .unwrap_or_else(|| panic!("case {case:?}: no spotFleetRequestId in {body}"))
}

/// The instances the fleet `fleet_id` is running, as the report `action` names them, looked for
/// until at least `expected` of them are there rather than waited out — a fleet's capacity is
/// placed on the store's own clock, so the answer is the one the service settled on however
/// fast the host runs.
async fn fleet_instances(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    id_parameter: &str,
    fleet_id: &str,
    expected: usize,
) -> Vec<String> {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let body = ec2_ok(router, REGION, case, action, &[p(id_parameter, fleet_id)]).await;
        let mut instance_ids = elements(&body, "instanceId");
        instance_ids.sort();
        instance_ids.dedup();
        if instance_ids.len() >= expected {
            return instance_ids;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {fleet_id} must be running {expected} instances, got \
             {instance_ids:?} in {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The two moves a termination makes, in the order the instance makes them.
const TERMINATION_MOVES: [&str; 2] = [SHUTTING_DOWN, TERMINATED];

/// Which door takes the fleet's instances down, which is what the rows of the first table
/// differ along.
#[derive(Debug, Clone, Copy)]
enum Door {
    /// `DeleteFleets` with `TerminateInstances`, on an EC2 Fleet.
    FleetDeletion,
    /// `CancelSpotFleetRequests` with `TerminateInstances`, on a Spot Fleet request.
    FleetCancellation,
}

/// THE RULE over the doors that take a FLEET's instances down: each publishes the
/// `shutting-down` it put the instance in and the `terminated` the clock then owes it.
#[tokio::test]
async fn every_door_that_terminates_a_fleets_instances_publishes_the_moves_it_made() {
    let router = emulator();
    let url = watched_queue(&router, REGION, "the fleet doors", "fleet-instance-moves").await;
    let mut watcher = Watcher::new(url);

    for (case, door) in [
        (
            "an EC2 Fleet deleted with its instances",
            Door::FleetDeletion,
        ),
        (
            "a Spot Fleet request cancelled with its instances",
            Door::FleetCancellation,
        ),
    ] {
        let instance_id = match door {
            Door::FleetDeletion => {
                let fleet_id =
                    ec2_fleet(&router, case, "fleet-deletion-moves", FLEET_TYPE_MAINTAIN, 1).await;
                let instances = fleet_instances(
                    &router,
                    case,
                    "DescribeFleetInstances",
                    "FleetId",
                    &fleet_id,
                    1,
                )
                .await;
                let instance_id = instances[0].clone();
                // The launch's own two moves, taken off the queue first so the deletion below
                // is read on its own.
                watcher
                    .events_for(&router, REGION, case, &instance_id, 2)
                    .await;
                ec2_ok(
                    &router,
                    REGION,
                    case,
                    "DeleteFleets",
                    &[
                        p("FleetId.1", fleet_id),
                        p("TerminateInstances", "true"),
                    ],
                )
                .await;
                instance_id
            }
            Door::FleetCancellation => {
                let fleet_id = spot_fleet(&router, case, 1).await;
                let instances = fleet_instances(
                    &router,
                    case,
                    "DescribeSpotFleetInstances",
                    "SpotFleetRequestId",
                    &fleet_id,
                    1,
                )
                .await;
                let instance_id = instances[0].clone();
                ec2_ok(
                    &router,
                    REGION,
                    case,
                    "CancelSpotFleetRequests",
                    &[
                        p("SpotFleetRequestId.1", fleet_id),
                        p("TerminateInstances", "true"),
                    ],
                )
                .await;
                instance_id
            }
        };

        let delivered = watcher
            .events_for(&router, REGION, case, &instance_id, TERMINATION_MOVES.len())
            .await;
        let announced = envelope_states(case, REGION, &instance_id, &delivered);
        assert_eq!(
            announced, TERMINATION_MOVES,
            "case {case:?}: expected {TERMINATION_MOVES:?} for {instance_id}, got {announced:?}"
        );
    }
}

/// THE RULE over a door that moves SOME of a fleet's instances: a scale-down publishes the
/// moves of the instances it terminated and nothing for the ones it left running.
#[tokio::test]
async fn a_scale_down_publishes_only_the_moves_of_the_instances_it_terminated() {
    let case = "a Spot Fleet scaled down from two units to one";
    let router = emulator();
    let url = watched_queue(&router, REGION, case, "fleet-scale-down-moves").await;
    let mut watcher = Watcher::new(url);

    let fleet_id = spot_fleet(&router, case, 2).await;
    let instances = fleet_instances(
        &router,
        case,
        "DescribeSpotFleetInstances",
        "SpotFleetRequestId",
        &fleet_id,
        2,
    )
    .await;

    ec2_ok(
        &router,
        REGION,
        case,
        "ModifySpotFleetRequest",
        &[
            p("SpotFleetRequestId", &fleet_id),
            p("TargetCapacity", "1"),
        ],
    )
    .await;

    // ONE of the two instances was terminated, and WHICH one is the fleet's own choice — so
    // the assertion is over the set: exactly one instance announced both of a termination's
    // moves, and the other announced nothing at all. The set is read once an instance has
    // announced both moves, looked for until the deadline passes rather than waited out: the
    // two moves are a transition span apart, so anything published for the instance left
    // running has had at least as long to arrive by then.
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        watcher.drain(&router, REGION, case).await;
        let settled = instances
            .iter()
            .any(|instance_id| watcher.states_of(instance_id).len() >= TERMINATION_MOVES.len());
        if settled {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the scale-down must announce the moves of the instance it \
             terminated, drained {:?} instead",
            instances
                .iter()
                .map(|instance_id| watcher.states_of(instance_id))
                .collect::<Vec<Vec<String>>>()
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    watcher.drain(&router, REGION, case).await;

    let mut announced_both: Vec<String> = Vec::new();
    for instance_id in &instances {
        let events: Vec<::serde_json::Value> = watcher.events_of(instance_id).to_vec();
        if events.is_empty() {
            continue;
        }
        let states = envelope_states(case, REGION, instance_id, &events);
        assert_eq!(
            states, TERMINATION_MOVES,
            "case {case:?}: {instance_id} was terminated, so it announces \
             {TERMINATION_MOVES:?}, got {states:?}"
        );
        announced_both.push(instance_id.clone());
    }
    assert_eq!(
        announced_both.len(),
        1,
        "case {case:?}: the scale-down terminated one of {instances:?}, so exactly one of them \
         announces its moves, got {announced_both:?}"
    );
}

/// THE RULE's other half: the event is the outcome of a MOVE, so a fleet call that moved no
/// instance publishes nothing — and the same instance, terminated by a caller naming it,
/// announces both of its moves on that same wiring, which is what makes the silence above a
/// fact about the call rather than about the bus.
#[tokio::test]
async fn a_fleet_call_that_terminates_nothing_publishes_nothing() {
    let router = emulator();
    let url = watched_queue(&router, REGION, "the silent doors", "fleet-silent-moves").await;
    let mut watcher = Watcher::new(url);

    // An EC2 Fleet DELETED with its instances left running, and a Spot Fleet scaled down under
    // the policy that keeps them: each changes the fleet and moves no instance.
    for (case, keeps_running) in [
        (
            "an EC2 Fleet deleted with its instances left running",
            true,
        ),
        (
            "a Spot Fleet scaled down under the policy that keeps its instances",
            false,
        ),
    ] {
        let instance_ids = if keeps_running {
            let fleet_id =
                ec2_fleet(&router, case, "fleet-left-running", FLEET_TYPE_MAINTAIN, 1).await;
            let instances = fleet_instances(
                &router,
                case,
                "DescribeFleetInstances",
                "FleetId",
                &fleet_id,
                1,
            )
            .await;
            // The launch's own two moves, taken off the queue so what follows is read on its
            // own.
            watcher
                .events_for(&router, REGION, case, &instances[0], 2)
                .await;
            ec2_ok(
                &router,
                REGION,
                case,
                "DeleteFleets",
                &[
                    p("FleetId.1", fleet_id),
                    p("TerminateInstances", "false"),
                ],
            )
            .await;
            instances
        } else {
            let fleet_id = spot_fleet(&router, case, 2).await;
            let instances = fleet_instances(
                &router,
                case,
                "DescribeSpotFleetInstances",
                "SpotFleetRequestId",
                &fleet_id,
                2,
            )
            .await;
            ec2_ok(
                &router,
                REGION,
                case,
                "ModifySpotFleetRequest",
                &[
                    p("SpotFleetRequestId", &fleet_id),
                    p("TargetCapacity", "1"),
                    p(
                        "ExcessCapacityTerminationPolicy",
                        EXCESS_CAPACITY_NO_TERMINATION,
                    ),
                ],
            )
            .await;
            instances
        };

        // Anything that call published would be on the queue by now: it has been answered, and
        // the launch's own moves have already been taken off.
        watcher.drain(&router, REGION, case).await;
        for instance_id in &instance_ids {
            let states = watcher.states_of(instance_id);
            assert!(
                states.is_empty(),
                "case {case:?}: the call moved {instance_id} nowhere, so it announces nothing, \
                 got {states:?}"
            );
        }

        // The control on the very same wiring: a caller terminating those instances moves them,
        // and both of their moves are published.
        let named: Vec<&str> = instance_ids.iter().map(String::as_str).collect();
        ec2_ok(
            &router,
            REGION,
            case,
            "TerminateInstances",
            &indexed("InstanceId", &named),
        )
        .await;
        for instance_id in &instance_ids {
            let delivered = watcher
                .events_for(&router, REGION, case, instance_id, TERMINATION_MOVES.len())
                .await;
            let announced = envelope_states(case, REGION, instance_id, &delivered);
            assert_eq!(
                announced, TERMINATION_MOVES,
                "case {case:?}: expected {TERMINATION_MOVES:?} for {instance_id}, got \
                 {announced:?}"
            );
        }
    }
}

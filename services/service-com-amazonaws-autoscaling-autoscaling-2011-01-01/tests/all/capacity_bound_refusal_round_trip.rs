// SPDX-License-Identifier: CC0-1.0

//! The WHOLE bound-refusal round trip of a group's capacity, answered inside a client's own
//! call sequence.
//!
//! RULE under test: a group whose `DesiredCapacity` sits inside the bounds it is configured
//! with holds that many members in service — reported on the FIRST read after the call that
//! set it, with no span of this service's own in between — while a capacity OUTSIDE those
//! bounds is refused (HTTP 400, `ValidationError`, the sentence naming the capacity the
//! request asked for and the bound of the stored group it crossed) and carries nothing out:
//! the group's three sizes, the members it holds, their lifecycle states, the Amazon EC2
//! instances behind them and its own scaling-activity log are all exactly what they were, for
//! as long as a client watches. The group is not wedged either: a capacity its bounds DO admit
//! is served afterwards, and the member it launches is in service on the first read that
//! follows that call and running at Amazon EC2 once EC2's own launch is over.
//!
//! The rows span what that rule generalises over: which bound the capacity crosses (above the
//! maximum, below the minimum), how far past it the request reaches, the bounds the group is
//! configured with, how many members it is holding while the refusal is answered, and WHICH
//! door the refusal comes through — `SetDesiredCapacity`, which words its refusal around its
//! own name and the one bound that was crossed, or `UpdateAutoScalingGroup`, which states the
//! capacity it was given between the two bounds the updated group would have. Each row writes
//! its own sentence out from its own numbers, so a message built from another request's values
//! fails the row rather than passing it.
//!
//! Nothing here waits for a span of THIS service's own: every observation of the group is
//! either a first read (which is the rule) or a watch that asserts the group did not move,
//! and the only poll is for a condition Amazon EC2's clock owes — an instance it was asked to
//! launch reaching `running`. The sibling suites own the halves of this that can be read
//! once: `capacity_intent_refusals_move_nothing` and `refused_capacity_change_holds_the_group`
//! own the refusal and the group it leaves behind, and
//! `lifecycle_clock_settles_for_the_next_request` owns when a move this service decided
//! becomes observable. What is under test here is the two together: the scenario a client
//! guarding its capacity changes against a group's own bounds drives from end to end.

use std::time::{Duration, Instant};

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_autoscaling_autoscaling_2011_01_01 as autoscaling;

use crate::lifecycle_hook_execution::{
    ec2_state, instance_states, poll_ec2_state, EC2_RUNNING, IN_SERVICE,
};
use crate::support::{
    borrowed, capacity_above_max_message, capacity_below_min_message, create_launch_template,
    desired_capacity_between_bounds_message, emulator, p, query, seed_subnets, tag_value,
    tag_values, xml_unescape,
};

/// The wire error code a capacity the group's bounds do not admit is refused with: the Query
/// protocol's common client refusal, the model declaring no error shape for a bound violation
/// (`smithy_query(query="operation",operation="SetDesiredCapacity")` lists only
/// `ScalingActivityInProgressFault` and `ResourceContentionFault`).
const VALIDATION_ERROR: &str = "ValidationError";

/// How often a row looks at the group inside its watch.
///
/// The guarantee under watch is settled by the two due instants the window covers rather than
/// by how closely the group is read, so the look is coarse: one pass costs several requests per
/// member, and a finer one would only multiply them. It is far below the window itself, so
/// every instant inside it is looked at either side of.
const WATCH_POLL: Duration = Duration::from_millis(250);

/// How long a row watches the group a refusal left behind.
///
/// Long enough to cover every instant this service owes a group of its own accord: the span a
/// member leaving a group waits for Amazon EC2 to end it
/// ([`autoscaling::state::MEMBER_TERMINATION`]) and the instant at which a group owed capacity
/// attempts a withdrawn launch again ([`autoscaling::state::WITHDRAWN_LAUNCH_RETRY`]). A
/// refusal starts neither, so a group that moves inside this window moved for no reason a
/// client asked for. It is a WATCH, not a wait: the row looks again until the window has
/// passed, so a loaded or a fast host only changes how many looks it makes.
fn watch_window() -> Duration {
    autoscaling::state::WITHDRAWN_LAUNCH_RETRY + autoscaling::state::MEMBER_TERMINATION
}

/// Which door the refused capacity change comes through, and how that operation words its
/// refusal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Door {
    /// `SetDesiredCapacity`, which sets the capacity ALONE: it names itself and the single
    /// bound of the stored group the request crossed.
    SetDesiredCapacity,
    /// `UpdateAutoScalingGroup`, which sets the three sizes together: it states the capacity
    /// it was handed between the two bounds the updated group would be configured with.
    UpdateAutoScalingGroup,
}

impl Door {
    /// The awsQuery action this door is.
    fn action(self) -> &'static str {
        match self {
            Self::SetDesiredCapacity => "SetDesiredCapacity",
            Self::UpdateAutoScalingGroup => "UpdateAutoScalingGroup",
        }
    }

    /// The whole `Message` the refusal carries for a group bounded by `min_size`/`max_size`
    /// and a request asking for `asked` — from the one formatter this crate's tests state each
    /// of these sentences in ([`crate::support`]), parameterised by this row's own numbers
    /// rather than taken from the implementation.
    fn message(self, asked: i32, min_size: i32, max_size: i32, crossed: Crossed) -> String {
        match self {
            Self::SetDesiredCapacity => match crossed {
                Crossed::Min => capacity_below_min_message(asked, min_size),
                Crossed::Max => capacity_above_max_message(asked, max_size),
            },
            Self::UpdateAutoScalingGroup => {
                desired_capacity_between_bounds_message(asked, min_size, max_size)
            }
        }
    }
}

/// Which of the group's two bounds the requested capacity crossed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Crossed {
    /// It is below the group's `MinSize`.
    Min,
    /// It is above its `MaxSize`.
    Max,
}

/// One row of the table.
struct Row {
    case: &'static str,
    /// The bounds the group is configured with.
    min_size: i32,
    max_size: i32,
    /// The capacity it is configured for, and goes on holding while the refusal is answered.
    held: i32,
    /// The capacity the refused request asks for.
    asked: i32,
    crossed: Crossed,
    door: Door,
}

/// ROW 1: five above a maximum of two, from a group holding one member — the shape a client
/// that guards a scale-out against the group's maximum drives.
#[tokio::test]
async fn a_capacity_far_above_the_maximum_is_refused_and_the_round_trip_completes() {
    round_trip(
        1,
        Row {
            case: "five above a maximum of two",
            min_size: 0,
            max_size: 2,
            held: 1,
            asked: 5,
            crossed: Crossed::Max,
            door: Door::SetDesiredCapacity,
        },
    )
    .await;
}

/// ROW 2: below a minimum of one, through the operation that sets the capacity alone.
#[tokio::test]
async fn a_capacity_below_the_minimum_is_refused_and_the_round_trip_completes() {
    round_trip(
        2,
        Row {
            case: "one below a minimum of one",
            min_size: 1,
            max_size: 3,
            held: 1,
            asked: 0,
            crossed: Crossed::Min,
            door: Door::SetDesiredCapacity,
        },
    )
    .await;
}

/// ROW 3: the SAME capacity on the same bounds through the group update, which words the
/// refusal around both bounds instead.
#[tokio::test]
async fn the_group_update_refuses_the_same_capacity_in_its_own_sentence() {
    round_trip(
        3,
        Row {
            case: "one below a minimum of one, through the group update",
            min_size: 1,
            max_size: 3,
            held: 1,
            asked: 0,
            crossed: Crossed::Min,
            door: Door::UpdateAutoScalingGroup,
        },
    )
    .await;
}

/// ROW 4: far above a higher maximum, from a group already holding more than one member.
#[tokio::test]
async fn a_capacity_far_above_a_higher_maximum_leaves_two_members_in_service() {
    round_trip(
        4,
        Row {
            case: "seven above a maximum of three, holding two",
            min_size: 1,
            max_size: 3,
            held: 2,
            asked: 7,
            crossed: Crossed::Max,
            door: Door::SetDesiredCapacity,
        },
    )
    .await;
}

/// Drive one row from end to end.
async fn round_trip(index: usize, row: Row) {
    let case = row.case;
    let (router, engine) = emulator();
    // Two subnets, in two Availability Zones, as a client places a group across: which zone a
    // member lands in is not what this suite is about, but a group placed across two is the
    // shape the scenario is driven in.
    let subnets = seed_subnets(&engine, 2);
    let placement = format!("{},{}", subnets[0].id, subnets[1].id);
    let template = format!("lt-bound-round-trip-{index}");
    create_launch_template(&router, &template).await;

    let group = format!("asg-bound-round-trip-{index}");
    let params = vec![
        p("AutoScalingGroupName", &group),
        p("LaunchTemplate.LaunchTemplateName", &template),
        p("MinSize", row.min_size.to_string()),
        p("MaxSize", row.max_size.to_string()),
        p("DesiredCapacity", row.held.to_string()),
        p("HealthCheckGracePeriod", "0"),
        p("VPCZoneIdentifier", &placement),
    ];
    let (status, body) = query(&router, "CreateAutoScalingGroup", &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the group must be created, got {status} with {body:?}"
    );

    // The capacity the group was configured for, on the FIRST read after the create: a client
    // that probes before it sleeps never pays an interval for a launch this service has
    // already made.
    let before = snapshot(&router, case, &group).await;
    assert_eq!(
        before.members.len(),
        usize::try_from(row.held).expect("a configured capacity is not negative"),
        "case {case:?}: the group must hold {} member(s) on the first read after the create, got \
         {:?}",
        row.held,
        before.members
    );
    assert!(
        before.members.iter().all(|(_, state)| state == IN_SERVICE),
        "case {case:?}: every member must be {IN_SERVICE:?} on the first read after the create, \
         got {:?}",
        before.members
    );
    assert_eq!(
        before.sizes,
        sizes(row.min_size, row.max_size, row.held),
        "case {case:?}: the group must report the sizes it was created with, got {:?}",
        before.sizes
    );
    // And the instances behind those members are the account's own, which Amazon EC2 brings up
    // on ITS clock: the one condition this row polls for.
    for (id, _) in &before.members {
        poll_ec2_state(&router, case, id, EC2_RUNNING).await;
    }

    // The refusal: the status, the code and the whole sentence this door words it in.
    let asked = row.asked.to_string();
    let mut refusal = vec![
        p("AutoScalingGroupName", &group),
        p("DesiredCapacity", &asked),
    ];
    if row.door == Door::SetDesiredCapacity {
        refusal.push(p("HonorCooldown", "false"));
    }
    let (status, body) = query(&router, row.door.action(), &borrowed(&refusal)).await;
    assert_eq!(
        status, 400,
        "case {case:?}: {} must refuse the capacity {}, got {status} with {body:?}",
        row.door.action(),
        row.asked
    );
    assert_eq!(
        tag_value(&body, "Code"),
        VALIDATION_ERROR,
        "case {case:?}: expected a {VALIDATION_ERROR} from {}, got {body:?}",
        row.door.action()
    );
    let wanted = row
        .door
        .message(row.asked, row.min_size, row.max_size, row.crossed);
    assert_eq!(
        xml_unescape(&tag_value(&body, "Message")),
        wanted,
        "case {case:?}: expected the message {wanted:?}, got {body:?}"
    );

    // And the whole of what the refusal did: nothing — on the first read after it, and for as
    // long as the group is watched.
    let until = Instant::now() + watch_window();
    loop {
        let now = snapshot(&router, case, &group).await;
        assert_eq!(
            now.members, before.members,
            "case {case:?}: a refused capacity change must leave the group's members as they \
             were ({:?}), got {:?}",
            before.members, now.members
        );
        assert_eq!(
            now.sizes, before.sizes,
            "case {case:?}: a refused capacity change must leave the group's sizes as they were \
             ({:?}), got {:?}",
            before.sizes, now.sizes
        );
        assert_eq!(
            now.activities, before.activities,
            "case {case:?}: a refused capacity change must record no scaling activity, got {} \
             where the group had {}",
            now.activities, before.activities
        );
        for (id, _) in &now.members {
            let state = ec2_state(&router, case, id).await;
            assert_eq!(
                state, EC2_RUNNING,
                "case {case:?}: Amazon EC2 must go on reporting {id} {EC2_RUNNING:?}, got \
                 {state:?}"
            );
        }
        if Instant::now() >= until {
            break;
        }
        tokio::time::sleep(WATCH_POLL).await;
    }

    // The group is not wedged: a capacity its own bounds admit is served, the member it
    // launches is in service on the FIRST read after that call, every member the group already
    // held is still there, and Amazon EC2 brings the new instance up.
    let inside = row.held + 1;
    let (status, body) = query(
        &router,
        "SetDesiredCapacity",
        &[
            ("AutoScalingGroupName", group.as_str()),
            ("DesiredCapacity", inside.to_string().as_str()),
            ("HonorCooldown", "false"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the capacity {inside} is inside the group's bounds and must be served, \
         got {status} with {body:?}"
    );
    let after = snapshot(&router, case, &group).await;
    assert_eq!(
        after.members.len(),
        usize::try_from(inside).expect("a capacity inside the group's bounds is not negative"),
        "case {case:?}: the served change must leave the group holding {inside} member(s) on the \
         first read after it, got {:?}",
        after.members
    );
    assert!(
        after.members.iter().all(|(_, state)| state == IN_SERVICE),
        "case {case:?}: every member must be {IN_SERVICE:?} on the first read after the served \
         change, got {:?}",
        after.members
    );
    for (id, _) in &before.members {
        assert!(
            after.members.iter().any(|(held, _)| held == id),
            "case {case:?}: a scale-out must keep the member {id}, got {:?}",
            after.members
        );
    }
    let launched: Vec<&String> = after
        .members
        .iter()
        .map(|(id, _)| id)
        .filter(|id| !before.members.iter().any(|(held, _)| &held == id))
        .collect();
    assert_eq!(
        launched.len(),
        1,
        "case {case:?}: the served change must launch exactly one member, got {:?} where the \
         group held {:?}",
        after.members,
        before.members
    );
    poll_ec2_state(&router, case, launched[0], EC2_RUNNING).await;
}

/// The group's three sizes, as the wire spells them.
fn sizes(min_size: i32, max_size: i32, desired_capacity: i32) -> (String, String, String) {
    (
        min_size.to_string(),
        max_size.to_string(),
        desired_capacity.to_string(),
    )
}

/// Everything one row watches about a group, read in the two requests a client reads it with.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Snapshot {
    /// Each member as `(InstanceId, LifecycleState)`, sorted by id — so a row asserting that a
    /// refusal moved nothing is about the SET of members the group holds and not about the
    /// order it happens to report them in, which is no part of the rule under test.
    members: Vec<(String, String)>,
    /// `(MinSize, MaxSize, DesiredCapacity)`.
    sizes: (String, String, String),
    /// How many scaling activities the group's log holds.
    activities: usize,
}

/// Read one [`Snapshot`] of the group.
async fn snapshot(router: &MultiServiceRouter, case: &str, group: &str) -> Snapshot {
    let mut members = instance_states(router, case, group).await;
    members.sort();
    let (status, body) = query(
        router,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", group)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the group {group:?} must be readable, got {status} with {body:?}"
    );
    let sizes = (
        tag_value(&body, "MinSize"),
        tag_value(&body, "MaxSize"),
        tag_value(&body, "DesiredCapacity"),
    );
    let (status, body) = query(
        router,
        "DescribeScalingActivities",
        &[("AutoScalingGroupName", group)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the activities of {group:?} must be readable, got {status} with {body:?}"
    );
    Snapshot {
        members,
        sizes,
        activities: tag_values(&body, "ActivityId").len(),
    }
}

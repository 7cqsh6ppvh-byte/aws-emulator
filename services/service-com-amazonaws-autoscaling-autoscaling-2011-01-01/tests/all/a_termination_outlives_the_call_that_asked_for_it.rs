// SPDX-License-Identifier: CC0-1.0

//! A termination a group makes is a REQUEST it makes of Amazon EC2, so it outlives the call
//! that asked for it.
//!
//! The rule under test: `TerminateInstanceInAutoScalingGroup` "simply makes a termination
//! request. The instances are not terminated immediately"
//! (`smithy_query(query="doc",shape="TerminateInstanceInAutoScalingGroup")`), so the instance
//! it names stays an instance the group holds — reported in the `Terminating`
//! `LifecycleState` — until the termination the group asked Amazon EC2 for is over. A
//! termination request naming an instance the group is taking out of service therefore owes
//! nothing further: it is SERVED with the activity of the step already under way (`Activity`
//! for the `InstanceId` form, `Activities` for the `InstanceIds` form), records no second
//! activity and moves the capacity no further. Once that termination is over the
//! group holds the instance no more, and the same request is refused `ValidationError` — the
//! refusal for an instance the group it names does not hold, or for an instance Amazon EC2
//! Auto Scaling manages at all when the request names no group.
//!
//! The table spans what the rule generalises over: how many instances the group holds, which
//! of them the request names, whether the second request names the instance through
//! `InstanceId` or through `InstanceIds`, whether it names the group, and whether it asks for
//! the decrement — the recorded case (one instance, named again through `InstanceId`) being
//! one row of it.
//!
//! Every row drives the service over the awsQuery wire and reads the group back through
//! `DescribeAutoScalingGroups` and the activity log through `DescribeScalingActivities`, so
//! no row can pass on an answer the service did not store. Every wait is a look for the
//! CONDITION the row waits on; nothing sleeps for a span.

use std::time::{Duration, Instant};

use smithy_server_runtime::MultiServiceRouter;

use crate::support::{
    borrowed, element_or_absent, new_engine, p, query, router_with, tag_value, tag_values,
    xml_unescape,
};

/// The launch source every group here is created from — a launch TEMPLATE, because no
/// account can create a launch configuration.
const LAUNCH_SOURCE: (&str, &str) = ("LaunchTemplate.LaunchTemplateName", "lt-1");

/// The zone every group here places its instances in.
const ZONE: (&str, &str) = ("AvailabilityZones.member.1", "us-west-2a");

/// The `LifecycleState` of a member on its way out of a group, spelled as the model's
/// `com.amazonaws.autoscaling#LifecycleState` enum spells it.
const TERMINATING: &str = "Terminating";

/// The `ScalingActivityStatusCode` a step that has begun and not finished is reported under,
/// from the model's own `com.amazonaws.autoscaling#ScalingActivityStatusCode`.
const IN_PROGRESS: &str = "InProgress";

/// How long a row waits for the release a termination under way owes before calling it a
/// failure.
///
/// A BACKSTOP, not a wait: every loop below looks AGAIN until the condition holds, so this
/// only turns a state that never arrives into a failure instead of a hang.
const DEADLINE: Duration = Duration::from_secs(60);

/// How long one look waits before looking again.
const LOOK_AGAIN: Duration = Duration::from_millis(25);

/// What one answered `TerminateInstanceInAutoScalingGroup` carried.
#[derive(Debug)]
struct Answer {
    status: u16,
    /// The awsQuery error code of a refusal, empty for a served call.
    code: String,
    /// The refusal's message, unescaped, empty for a served call.
    message: String,
    body: String,
}

/// Post one `TerminateInstanceInAutoScalingGroup`, naming the instance in the form the row
/// chose.
async fn terminate(
    router: &MultiServiceRouter,
    group_name: Option<&str>,
    instance_id: &str,
    as_list: bool,
    should_decrement: bool,
) -> Answer {
    let mut params = vec![p(
        "ShouldDecrementDesiredCapacity",
        if should_decrement { "true" } else { "false" },
    )];
    if let Some(group_name) = group_name {
        params.push(p("AutoScalingGroupName", group_name));
    }
    if as_list {
        params.push(p("InstanceIds.member.1", instance_id));
    } else {
        params.push(p("InstanceId", instance_id));
    }
    let (status, body) = query(
        router,
        "TerminateInstanceInAutoScalingGroup",
        &borrowed(&params),
    )
    .await;
    Answer {
        status,
        code: tag_value(&body, "Code"),
        message: xml_unescape(&tag_value(&body, "Message")),
        body,
    }
}

/// Create a group holding `desired_capacity` instances and answer the ids it reports, oldest
/// first.
async fn create_group(router: &MultiServiceRouter, name: &str, desired_capacity: i32) -> Vec<String> {
    let params = vec![
        p("AutoScalingGroupName", name),
        p(LAUNCH_SOURCE.0, LAUNCH_SOURCE.1),
        p("MinSize", "0"),
        p("MaxSize", "4"),
        p("DesiredCapacity", desired_capacity.to_string()),
        p(ZONE.0, ZONE.1),
    ];
    let (status, body) = query(router, "CreateAutoScalingGroup", &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "creating {name:?} must succeed, got {status} with {body:?}"
    );
    let members = members(router, name).await;
    assert_eq!(
        members.len(),
        usize::try_from(desired_capacity).expect("a capacity is a count"),
        "the group {name:?} must hold the capacity it was created with, got {members:?}"
    );
    members
        .into_iter()
        .map(|(instance_id, _)| instance_id)
        .collect()
}

/// What the group reports for each instance it holds, as `(instance id, LifecycleState)`.
async fn members(router: &MultiServiceRouter, name: &str) -> Vec<(String, String)> {
    let (status, body) = query(
        router,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", name)],
    )
    .await;
    assert_eq!(
        status, 200,
        "reading {name:?} back must succeed, got {status} with {body:?}"
    );
    let instances = element_or_absent(&body, "Instances").unwrap_or_default();
    tag_values(instances, "InstanceId")
        .into_iter()
        .zip(tag_values(instances, "LifecycleState"))
        .collect()
}

/// The `DesiredCapacity` the group reports.
async fn desired_capacity(router: &MultiServiceRouter, name: &str) -> String {
    let (status, body) = query(
        router,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", name)],
    )
    .await;
    assert_eq!(
        status, 200,
        "reading {name:?} back must succeed, got {status} with {body:?}"
    );
    tag_value(&body, "DesiredCapacity")
}

/// Every activity id the group's own log reports, newest first.
async fn activity_ids(router: &MultiServiceRouter, name: &str) -> Vec<String> {
    let (status, body) = query(
        router,
        "DescribeScalingActivities",
        &[("AutoScalingGroupName", name)],
    )
    .await;
    assert_eq!(
        status, 200,
        "reading the activity log of {name:?} must succeed, got {status} with {body:?}"
    );
    tag_values(&body, "ActivityId")
}

/// The `LifecycleState` the group reports for `instance_id`, or `None` once it holds the
/// instance no more.
async fn state_of(router: &MultiServiceRouter, name: &str, instance_id: &str) -> Option<String> {
    members(router, name)
        .await
        .into_iter()
        .find(|(id, _)| id == instance_id)
        .map(|(_, state)| state)
}

/// Look again until the group holds `instance_id` no more: the release the termination it
/// asked Amazon EC2 for owes, which no further Auto Scaling call drives.
async fn wait_for_release(case: &str, router: &MultiServiceRouter, name: &str, instance_id: &str) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let held = members(router, name).await;
        if held.iter().all(|(id, _)| id != instance_id) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the group {name:?} never released {instance_id}; last read {held:?}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The message a termination naming an instance the group it NAMED does not hold is refused
/// with: fixed text, with the instance id and the group name from the request.
fn not_part_of_group_message(instance_id: &str, group_name: &str) -> String {
    format!("Instance {instance_id} is not part of Auto Scaling group {group_name}.")
}

/// The message a termination that names ONE instance and NO group is refused with when no
/// group of the account manages that instance: fixed text whose one variable part is the
/// instance id from the request.
fn no_managed_instance_message(instance_id: &str) -> String {
    format!("Instance Id not found - No managed instance found for instance ID: {instance_id}")
}

/// One row: how many instances the group holds, which of them the row names, and how the
/// SECOND request names it.
struct Row {
    case: &'static str,
    /// The instances the group is created holding.
    held: i32,
    /// The 1-based position of the instance both requests name.
    named: usize,
    /// Whether the first request asks for the decrement.
    first_decrements: bool,
    /// Whether the second request names the instance through `InstanceIds` rather than
    /// `InstanceId`.
    second_as_list: bool,
    /// Whether the second request names the group.
    second_names_the_group: bool,
    /// Whether the second request asks for the decrement.
    second_decrements: bool,
}

/// A second termination of an instance the group is already taking out of service is SERVED
/// with the activity of that step, records no second activity and moves the capacity no
/// further — and once that termination is over the same request is refused.
#[tokio::test]
async fn an_instance_the_group_is_taking_out_of_service_can_be_named_again() {
    let rows = [
        Row {
            case: "the only instance of the group, named again through InstanceId",
            held: 1,
            named: 1,
            first_decrements: true,
            second_as_list: false,
            second_names_the_group: false,
            second_decrements: false,
        },
        Row {
            case: "the only instance, named again through InstanceId with the decrement",
            held: 1,
            named: 1,
            first_decrements: true,
            second_as_list: false,
            second_names_the_group: true,
            second_decrements: true,
        },
        Row {
            case: "the oldest of three, named again through InstanceIds",
            held: 3,
            named: 1,
            first_decrements: true,
            second_as_list: true,
            second_names_the_group: true,
            second_decrements: false,
        },
        Row {
            case: "the newest of three, replaced by the first call, named again as a list",
            held: 3,
            named: 3,
            first_decrements: false,
            second_as_list: true,
            second_names_the_group: true,
            second_decrements: true,
        },
        Row {
            case: "one of two, replaced by the first call, named again through InstanceId",
            held: 2,
            named: 2,
            first_decrements: false,
            second_as_list: false,
            second_names_the_group: false,
            second_decrements: false,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        // One emulator per row: the instance ids of this row alone, so a request that names
        // no group resolves the group from the instance unambiguously.
        let router = router_with(new_engine());
        let name = format!("asg-under-way-{index}");
        let held = create_group(&router, &name, row.held).await;
        let named = held[row.named - 1].clone();

        // The call that STARTS the termination.
        let first = terminate(&router, Some(&name), &named, false, row.first_decrements).await;
        assert_eq!(
            first.status, 200,
            "case {:?}: the first termination must succeed, got {} with {:?} {:?}",
            row.case, first.status, first.code, first.message
        );
        let started = tag_value(&first.body, "ActivityId");
        assert!(
            !started.is_empty(),
            "case {:?}: the first termination must answer with its activity, got {:?}",
            row.case, first.body
        );
        let capacity = desired_capacity(&router, &name).await;
        let log = activity_ids(&router, &name).await;

        // The instance is still an instance the group HOLDS: the call made a termination
        // request of Amazon EC2, which has not ended the instance yet.
        let state = state_of(&router, &name, &named).await;
        assert_eq!(
            state.as_deref(),
            Some(TERMINATING),
            "case {:?}: expected the group to report {named} {TERMINATING:?} while the \
             termination it asked Amazon EC2 for runs, got {state:?}",
            row.case
        );

        // So naming it AGAIN, in the form this row chose, is served with the step already
        // under way.
        let group_name = row.second_names_the_group.then_some(name.as_str());
        let again = terminate(
            &router,
            group_name,
            &named,
            row.second_as_list,
            row.second_decrements,
        )
        .await;
        assert_eq!(
            again.status, 200,
            "case {:?}: naming an instance the group is taking out of service again must be \
             served, got {} with {:?} {:?}",
            row.case, again.status, again.code, again.message
        );
        // One activity, in the member the FORM of the request selects.
        let (selected, unselected) = if row.second_as_list {
            ("Activities", "Activity")
        } else {
            ("Activity", "Activities")
        };
        assert!(
            element_or_absent(&again.body, selected).is_some(),
            "case {:?}: expected the answer to carry {selected}, got {:?}",
            row.case,
            again.body
        );
        assert!(
            element_or_absent(&again.body, unselected).is_none(),
            "case {:?}: expected no {unselected} member, got {:?}",
            row.case,
            again.body
        );
        // It is the activity of the termination the FIRST call started — its own id — at the
        // milestone a step that has begun is at, and it states no reason of its own: nothing
        // newly asked for a change of the group.
        for (member, expected) in [
            ("ActivityId", started.clone()),
            ("Description", format!("Terminating EC2 instance: {named}")),
            ("StatusCode", IN_PROGRESS.to_string()),
            ("Progress", "0".to_string()),
            ("Cause", String::new()),
        ] {
            let actual = tag_value(&again.body, member);
            assert_eq!(
                actual, expected,
                "case {:?}: expected the restated activity's {member} to be {expected:?}, got \
                 {actual:?} in {:?}",
                row.case, again.body
            );
        }
        // And nothing was recorded or moved by it: the step was already under way.
        let after = activity_ids(&router, &name).await;
        assert_eq!(
            after, log,
            "case {:?}: a call that found the termination already under way records no second \
             activity, got {after:?} after {log:?}",
            row.case
        );
        let capacity_after = desired_capacity(&router, &name).await;
        assert_eq!(
            capacity_after, capacity,
            "case {:?}: the capacity is decremented once per instance taken out of service, \
             got {capacity_after} after {capacity}",
            row.case
        );

        // Once the termination is over the group holds the instance no more — and then the
        // very same request is refused, naming the group where the request named one and the
        // instance alone where it did not.
        wait_for_release(row.case, &router, &name, &named).await;
        let gone = terminate(
            &router,
            group_name,
            &named,
            row.second_as_list,
            row.second_decrements,
        )
        .await;
        assert_eq!(
            gone.status, 400,
            "case {:?}: an instance no group holds is refused, got {} with {:?}",
            row.case, gone.status, gone.body
        );
        assert_eq!(
            gone.code, "ValidationError",
            "case {:?}: expected the ValidationError code, got {:?}",
            row.case, gone.body
        );
        let expected = if row.second_names_the_group || row.second_as_list {
            not_part_of_group_message(&named, &name)
        } else {
            no_managed_instance_message(&named)
        };
        assert_eq!(
            gone.message, expected,
            "case {:?}: expected the message {expected:?}, got {:?}",
            row.case, gone.message
        );
    }
}

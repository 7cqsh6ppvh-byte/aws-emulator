// SPDX-License-Identifier: CC0-1.0

//! A group's scaling-activity history is CUMULATIVE, and the read reports it as a list.
//!
//! The rules under test, each asserted over a SET of inputs rather than over the one
//! recorded case:
//!
//! 1. A capacity change APPENDS one scaling activity per instance it moves and takes none
//!    away, so every step a group has taken is still reported after a later step — a group
//!    scaled back to zero still reports the launch that preceded the termination.
//!    `DescribeScalingActivities` reports those activities as the members of one list,
//!    newest-started first, so each of them is addressable by its position whether the
//!    history holds one step or several.
//! 2. The capacity clause of an activity's `Cause` is ONE wording for every step this
//!    service records — `<what asked for the change> changing the desired capacity from
//!    <from> to <to>.` — whether the request stated the capacity directly or stated the
//!    bounds the group was left with. The clause names the request that asked, and the
//!    activity of an instance the group's own convergence moved states the convergence's
//!    clause after it.
//! 3. A SCALE-IN also picks which member pays for the change, which is a reason its
//!    activity began: the cause of a termination the group's own scale-in chose ends with
//!    the clause naming the instance that choice fell on. A launch, which selects nothing,
//!    carries no such clause.
//!
//! The rows below differ along what those rules generalise over: how many instances the
//! group launched, how the capacity change was asked for (the group's bounds or its desired
//! capacity), whether the capacity it was left with is zero, and whether a terminating
//! lifecycle hook held the step the history records.

use smithy_server_runtime::MultiServiceRouter;

use crate::lifecycle_hook_execution::{
    complete, create_group, fixture, held_actions, poll_states, put_hook, CONTINUE, IN_SERVICE,
    TERMINATING, TERMINATING_WAIT,
};
use crate::support::{borrowed, list_members, p, query, tag_value, tag_values, xml_unescape};

/// How the request that scaled the group asked for the capacity it was left with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    /// As the group's own bounds, through `UpdateAutoScalingGroup`.
    Bounds,
    /// As the desired capacity on its own, through `SetDesiredCapacity`.
    DesiredCapacity,
}

/// One row: a group that launched `launched` instances and was then scaled to `left_with`.
#[derive(Debug, Clone, Copy)]
struct Row {
    case: &'static str,
    launched: i32,
    left_with: i32,
    asked: Asked,
    /// Whether a terminating lifecycle hook holds the terminations this row makes.
    hook: bool,
}

/// The hook name the rows that hold their terminations use.
const HOOK: &str = "hook-terminating";

/// What a launch activity of `instance_id` describes, and what a termination of it does.
///
/// Written out here rather than taken from the crate — a test that re-used the
/// implementation's own literal would assert nothing. From the descriptions Amazon EC2 Auto
/// Scaling records for the two steps, as the recorded activity history of a launch-template
/// group spells them.
fn launch_description(instance_id: &str) -> String {
    format!("Launching a new EC2 instance: {instance_id}")
}

fn terminate_description(instance_id: &str) -> String {
    format!("Terminating EC2 instance: {instance_id}")
}

/// The clause of a cause that names the request which asked for the change, for each form a
/// request may state it in.
///
/// RULE 2 written out: one capacity clause, `changing the desired capacity from <from> to
/// <to>.`, after the subject that asked — the group's new bounds for an update of its
/// constraints, and the capacity itself for a request that set it directly.
fn asked_clause(asked: Asked, left_with: i32, from: i32, to: i32) -> String {
    match asked {
        Asked::Bounds => format!(
            "a user request update of AutoScalingGroup constraints to min: 0, max: \
             {left_with}, desired: {left_with} changing the desired capacity from {from} to \
             {to}."
        ),
        Asked::DesiredCapacity => format!(
            "a user request explicitly set group desired capacity changing the desired \
             capacity from {from} to {to}."
        ),
    }
}

/// The clause of a cause that names the step the group's own convergence took to meet the
/// capacity it was asked for.
fn convergence_clause(launched: bool, from: i32, to: i32) -> String {
    if launched {
        format!(
            "an instance was started in response to a difference between desired and actual \
             capacity, increasing the capacity from {from} to {to}."
        )
    } else {
        format!(
            "an instance was taken out of service in response to a difference between \
             desired and actual capacity, shrinking the capacity from {from} to {to}."
        )
    }
}

/// The clause a scale-in's cause ends with: the instance the group's termination policy
/// picked to pay for the capacity the change asked for.
///
/// RULE 3 written out, from the clause Amazon EC2 Auto Scaling records for a scale-in
/// activity. One variable part, the instance id.
fn selected_clause(instance_id: &str) -> String {
    format!("instance {instance_id} was selected for termination.")
}

/// The clause of the cause of the launch a group's own creation asked for.
fn created_clause(launched: i32) -> String {
    format!(
        "a user request created an AutoScalingGroup changing the desired capacity from 0 to \
         {launched}."
    )
}

/// Scale `group` to `left_with`, in the form the row states.
async fn scale(router: &MultiServiceRouter, case: &str, group: &str, asked: Asked, left_with: i32) {
    let left_with = left_with.to_string();
    let (action, params) = match asked {
        Asked::Bounds => (
            "UpdateAutoScalingGroup",
            vec![
                p("AutoScalingGroupName", group),
                p("MinSize", "0"),
                p("MaxSize", left_with.clone()),
                p("DesiredCapacity", left_with.clone()),
            ],
        ),
        Asked::DesiredCapacity => (
            "SetDesiredCapacity",
            vec![
                p("AutoScalingGroupName", group),
                p("DesiredCapacity", left_with.clone()),
            ],
        ),
    };
    let (status, body) = query(router, action, &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {action} to {left_with} must be served, got {status} with {body:?}"
    );
}

/// Release every terminating hold the group has taken, one callback per hold.
async fn release_every_hold(
    router: &MultiServiceRouter,
    engine: &std::sync::Arc<engine::InMemoryEngine>,
    case: &str,
    group: &str,
    expected_holds: usize,
) {
    let deadline = std::time::Instant::now() + crate::lifecycle_hook_execution::DEADLINE;
    loop {
        let holds = held_actions(engine, group);
        if holds.len() == expected_holds {
            for (_, _, token) in holds {
                complete(
                    router,
                    case,
                    group,
                    HOOK,
                    &[
                        ("LifecycleActionToken", token.as_str()),
                        ("LifecycleActionResult", CONTINUE),
                    ],
                )
                .await;
            }
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: the group must hold {expected_holds} terminating action(s), got \
             {holds:?}"
        );
        tokio::time::sleep(crate::lifecycle_hook_execution::POLL).await;
    }
}

/// Look at the group until `count` of the instances it holds are reported `expected`.
///
/// Waits for the CONDITION rather than for a span: a row that scales part of a group down
/// leaves it holding instances in two states at once, so this counts the ones it is waiting
/// for instead of requiring every instance to be in one state.
async fn poll_until_count_in_state(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    expected: &str,
    count: i32,
) {
    let count = usize::try_from(count).expect("a capacity is a count");
    let deadline = std::time::Instant::now() + crate::lifecycle_hook_execution::DEADLINE;
    loop {
        let states =
            crate::lifecycle_hook_execution::reported_states(router, case, group).await;
        if states.iter().filter(|state| *state == expected).count() == count {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: the group must report {count} instance(s) in {expected:?}, got \
             {states:?}"
        );
        tokio::time::sleep(crate::lifecycle_hook_execution::POLL).await;
    }
}

/// Look at the group until every instance it still holds is reported `expected`, and it holds
/// `count` of them.
async fn poll_held(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    expected: &str,
    count: i32,
) -> Vec<String> {
    let count = usize::try_from(count).expect("a capacity is a count");
    poll_states(router, case, group, expected, count).await
}

/// RULES 1, 2 and 3: the history a group's steps leave behind, read back as a list.
#[tokio::test]
async fn a_group_reports_every_activity_it_recorded() {
    let rows = [
        // The recorded case: one instance under a launch template, a terminating hook, and
        // the group scaled to zero by its own bounds.
        Row {
            case: "one instance, scaled to zero by the group's bounds, held by a terminating \
                   hook",
            launched: 1,
            left_with: 0,
            asked: Asked::Bounds,
            hook: true,
        },
        Row {
            case: "one instance, scaled to zero by its desired capacity",
            launched: 1,
            left_with: 0,
            asked: Asked::DesiredCapacity,
            hook: false,
        },
        Row {
            case: "two instances, scaled to zero by the group's bounds",
            launched: 2,
            left_with: 0,
            asked: Asked::Bounds,
            hook: false,
        },
        Row {
            case: "two instances, scaled in to one by its desired capacity, held by a \
                   terminating hook",
            launched: 2,
            left_with: 1,
            asked: Asked::DesiredCapacity,
            hook: true,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        // One emulator per row: each row is its own account, so the activities of one row
        // never explain another's.
        let (router, engine, subnet) = fixture().await;
        let group = format!("asg-history-{index}");
        create_group(&router, case, &group, &subnet, row.launched, &[]).await;
        let launched = poll_held(&router, case, &group, IN_SERVICE, row.launched).await;
        assert_eq!(
            launched.len(),
            usize::try_from(row.launched).expect("a capacity is a count"),
            "case {case:?}: the group must hold the instances it launched, got {launched:?}"
        );

        if row.hook {
            put_hook(&router, case, &group, HOOK, TERMINATING, CONTINUE).await;
        }
        let moved = usize::try_from(row.launched - row.left_with).expect("a scale-in count");
        scale(&router, case, &group, row.asked, row.left_with).await;
        if row.hook {
            // Every instance the scale-in takes out of service waits at the hook, and each
            // hold is released by its own callback.
            poll_until_count_in_state(
                &router,
                case,
                &group,
                TERMINATING_WAIT,
                row.launched - row.left_with,
            )
            .await;
            release_every_hold(&router, &engine, case, &group, moved).await;
        }
        let left = poll_held(&router, case, &group, IN_SERVICE, row.left_with).await;

        let (status, body) = query(
            &router,
            "DescribeScalingActivities",
            &[("AutoScalingGroupName", group.as_str())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeScalingActivities must answer 200, got {status} with \
             {body:?}"
        );

        // RULE 1: one addressable member per activity the group recorded — the launches and
        // the terminations — each carrying its own id.
        let members = list_members(&body, "Activities");
        let expected = usize::try_from(row.launched).expect("a count") + moved;
        assert_eq!(
            members.len(),
            expected,
            "case {case:?}: expected {expected} activity member(s), got {members:?}"
        );
        let ids = tag_values(&body, "ActivityId");
        assert_eq!(
            ids.iter().collect::<std::collections::BTreeSet<_>>().len(),
            expected,
            "case {case:?}: every member must carry its own activity id, got {ids:?}"
        );

        // Newest-started first: the terminations this change made come before the launches
        // that preceded them.
        let described: Vec<String> = members
            .iter()
            .map(|member| tag_value(member, "Description"))
            .collect();
        for (position, description) in described.iter().enumerate().take(moved) {
            assert!(
                description.starts_with("Terminating EC2 instance: "),
                "case {case:?}: position {position} must describe a termination, got \
                 {description:?}"
            );
        }
        // RULE 1: the launch of every instance the group ever held is STILL reported, the
        // ones a later step took out of service included.
        for instance_id in &launched {
            let wanted = launch_description(instance_id);
            assert!(
                described.contains(&wanted),
                "case {case:?}: the launch of {instance_id} must still be reported, got \
                 {described:?}"
            );
        }
        // And one termination per instance the change took out of service: the ones the
        // group no longer holds.
        let gone: Vec<&String> = launched
            .iter()
            .filter(|instance_id| !left.contains(instance_id))
            .collect();
        assert_eq!(
            gone.len(),
            moved,
            "case {case:?}: the change must have taken {moved} instance(s) out of service, \
             got {gone:?}"
        );
        for instance_id in gone {
            let wanted = terminate_description(instance_id);
            assert!(
                described.contains(&wanted),
                "case {case:?}: the termination of {instance_id} must be reported, got \
                 {described:?}"
            );
        }

        // RULE 2: the capacity clause of every cause reads one way, whichever form the
        // request stated the capacity in, and the activity of an instance the convergence
        // moved states the convergence's clause after the request's.
        let causes: Vec<String> = members
            .iter()
            .map(|member| xml_unescape(&tag_value(member, "Cause")))
            .collect();
        let scale_in_asked = asked_clause(row.asked, row.left_with, row.launched, row.left_with);
        let scale_in_step = convergence_clause(false, row.launched, row.left_with);
        for (position, cause) in causes.iter().enumerate().take(moved) {
            assert!(
                cause.contains(&scale_in_asked),
                "case {case:?}: the cause at position {position} must state \
                 {scale_in_asked:?}, got {cause:?}"
            );
            assert!(
                cause.contains(&scale_in_step),
                "case {case:?}: the cause at position {position} must state \
                 {scale_in_step:?}, got {cause:?}"
            );
        }
        // RULE 3: each termination's cause names the instance the scale-in selected, and
        // the selection falls on the instances the group no longer holds.
        for (position, cause) in causes.iter().enumerate().take(moved) {
            let described = &described[position];
            let instance_id = described
                .strip_prefix("Terminating EC2 instance: ")
                .unwrap_or_default();
            let selected = selected_clause(instance_id);
            assert!(
                cause.ends_with(&selected),
                "case {case:?}: the cause at position {position} must end with {selected:?}, \
                 got {cause:?}"
            );
        }

        let created = created_clause(row.launched);
        let launch_step = convergence_clause(true, 0, row.launched);
        for (position, cause) in causes.iter().enumerate().skip(moved) {
            assert!(
                cause.contains(&created),
                "case {case:?}: the cause at position {position} must state {created:?}, got \
                 {cause:?}"
            );
            assert!(
                cause.contains(&launch_step),
                "case {case:?}: the cause at position {position} must state \
                 {launch_step:?}, got {cause:?}"
            );
            // RULE 3: a launch selects nothing, so it carries no selection clause.
            assert!(
                !cause.contains("was selected for termination"),
                "case {case:?}: the launch cause at position {position} must name no \
                 selection, got {cause:?}"
            );
        }
    }
}
